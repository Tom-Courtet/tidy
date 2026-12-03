//! Fichiers vus par le Shell de l'Explorateur : icônes et miniatures, menu
//! contextuel natif, glisser-déposer vers une autre application.
//!
//! Tout passe par les objets du Shell (`IShellItem…`), comme dans l'Explorateur :
//! mêmes icônes, mêmes entrées de menu (y compris celles des logiciels installés),
//! même glisser-déposer. Rien n'est supprimé ici : l'entrée « Supprimer » du menu natif
//! est celle de l'Explorateur (corbeille, sauf Maj+Suppr choisi par l'utilisateur).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, LPARAM, POINT, S_OK,
    SIZE, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IBindCtx, IDataObject, IPersistFile,
    STGM_READ,
};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, IDropSource, IDropSource_Impl,
    OleInitialize, OleUninitialize,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, BHID_SFUIObject, CMF_EXTENDEDVERBS, CMF_NORMAL, CMIC_MASK_CONTROL_DOWN,
    CMIC_MASK_PTINVOKE, CMIC_MASK_SHIFT_DOWN, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX,
    GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, IShellItem, IShellItemArray,
    IShellItemImageFactory, IShellLinkW, SHCreateDataObject, SHCreateItemFromIDList,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHDoDragDrop,
    SHParseDisplayName, SIGDN_FILESYSPATH, SIIGBF, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::HMENU;
use windows::core::{BOOL, HRESULT, Interface, PCSTR, PCWSTR, PSTR};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, ReleaseDC, ScreenToClient,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VK_CONTROL, VK_LBUTTON, VK_RBUTTON, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SHDefExtractIconW, SetWindowSubclass,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetIconInfo, GetSystemMetrics, HICON,
    ICONINFO, PostMessageW, SM_SWAPBUTTON, SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_DRAWITEM, WM_INITMENUPOPUP, WM_LBUTTONUP, WM_MEASUREITEM,
    WM_MENUCHAR, WM_NULL,
};

use super::icons::{ComGuard, Pidl, com_init};
use super::{desktop, from_wide, screens, wide, window};
use crate::convert::{apply_icon_mask, bgra_to_rgba, expand_env, icon_side, shell_path};
use crate::{FileDragEnd, IconImage};

/// `CMIC_MASK_UNICODE` (shobjidl.h) : les champs `…W` de la commande sont remplis.
const CMIC_MASK_UNICODE: u32 = 0x0000_4000;
/// `CMIC_MASK_ASYNCOK` (shobjidl.h) : la commande peut se terminer après le retour.
const CMIC_MASK_ASYNCOK: u32 = 0x0010_0000;
/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)` : l'utilisateur a annulé (confirmation…).
const CANCELLED: i32 = 0x8007_04C7_u32 as i32;
/// Identifiants des commandes du Shell dans notre menu : de 1 à 0x7FFF.
const FIRST_COMMAND: u32 = 1;
const LAST_COMMAND: u32 = 0x7FFF;
/// Identifiant de la sous-classe qui relaie les messages du menu (unique ici).
const MENU_SUBCLASS_ID: usize = 0x7469_6D6E; // « timn »

/// Session OLE sur ce thread (presse-papiers des commandes « Copier » et « Couper »,
/// glisser-déposer), refermée à la fin si on l'a ouverte.
struct Ole(bool);

impl Ole {
    fn init() -> Result<Self> {
        // SAFETY: appel sans pointeur. Échec si le thread est déjà en mode COM
        // « multithread » : OLE y est impossible, on le signale.
        unsafe { OleInitialize(None) }.context("OLE indisponible sur ce thread")?;
        Ok(Self(true))
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: équilibre l'OleInitialize réussi de `init`, sur le même thread.
            unsafe { OleUninitialize() };
        }
    }
}

/// Élément d'identification absolu de chaque chemin.
fn pidls(paths: &[PathBuf]) -> Result<Vec<Pidl>> {
    paths
        .iter()
        .map(|path| {
            let name = wide(&shell_path(&path.to_string_lossy()));
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            // SAFETY: nom terminé par un zéro, vivant pendant l'appel ; le Shell alloue
            // `pidl`, confié aussitôt à un `Pidl` qui le libère.
            unsafe {
                SHParseDisplayName(PCWSTR(name.as_ptr()), None::<&IBindCtx>, &mut pidl, 0, None)
            }
            .with_context(|| format!("{} inconnu du Shell", path.display()))?;
            if pidl.is_null() {
                bail!("{} inconnu du Shell", path.display());
            }
            Ok(Pidl(pidl))
        })
        .collect()
}

fn raw_pidls(pidls: &[Pidl]) -> Vec<*const ITEMIDLIST> {
    pidls.iter().map(|p| p.0 as *const ITEMIDLIST).collect()
}

fn item_array(pidls: &[Pidl]) -> Result<IShellItemArray> {
    let raw = raw_pidls(pidls);
    // SAFETY: éléments absolus valides (gardés en vie par `pidls`) ; le tableau du Shell
    // en fait sa propre copie.
    Ok(unsafe { SHCreateShellItemArrayFromIDLists(&raw)? })
}

/// Fenêtre de Tidy de ce titre, sur ce thread.
fn owner(window_title: &str) -> Result<HWND> {
    window::find_titled(window_title)
        .map(HWND)
        .with_context(|| format!("fenêtre « {window_title} » introuvable"))
}

// --- Icônes ---------------------------------------------------------------------

/// HBITMAP rendu par le Shell, détruit à la fin.
struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: bitmap créé pour nous par GetImage, sélectionné dans aucun contexte.
        unsafe { DeleteObject(self.0) };
    }
}

/// Pixels d'un bitmap, en RGBA non prémultiplié.
fn read_bitmap(bitmap: &Bitmap) -> Result<IconImage> {
    let mut info = BITMAP::default();
    // SAFETY: `info` est une BITMAP dont la taille est passée à l'API.
    let n = unsafe {
        GetObjectW(
            bitmap.0,
            std::mem::size_of::<BITMAP>() as i32,
            (&mut info as *mut BITMAP).cast(),
        )
    };
    if n == 0 || info.bmWidth <= 0 || info.bmHeight == 0 {
        bail!("bitmap illisible");
    }
    let (width, height) = (info.bmWidth, info.bmHeight.abs());
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Hauteur négative : lignes de haut en bas.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; width as usize * height as usize * 4];
    // SAFETY: contexte de l'écran, rendu juste après ; `bgra` a la place des `height`
    // lignes de 32 bits demandées par l'en-tête.
    let lines = unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let lines = GetDIBits(
            dc,
            bitmap.0,
            0,
            height as u32,
            bgra.as_mut_ptr().cast(),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(std::ptr::null_mut(), dc);
        lines
    };
    if lines != height {
        bail!("pixels du bitmap illisibles");
    }
    Ok(IconImage {
        width: width as u32,
        height: height as u32,
        rgba: bgra_to_rgba(&bgra),
    })
}

/// Icône (ou miniature) d'un élément, telle que l'Explorateur la dessine.
pub fn file_icon(path: &Path, size_px: u32, thumbnail: bool) -> Result<IconImage> {
    com_init();
    let side = icon_side(size_px) as i32;
    // Raccourci : lu directement (voir `link_icon`), sinon comme les autres fichiers.
    if is_link(path) {
        match link_icon(path, side) {
            Ok(icon) => return Ok(icon),
            Err(e) => log::debug!("icône du raccourci {} : {e:#}", path.display()),
        }
    }
    let name = wide(&shell_path(&path.to_string_lossy()));
    // SAFETY: nom terminé par un zéro, vivant pendant l'appel.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None::<&IBindCtx>)? };
    let size = SIZE { cx: side, cy: side };
    let image = |flags: SIIGBF| -> Result<IconImage> {
        // SAFETY: méthode de l'objet créé ci-dessus ; le bitmap rendu est confié à
        // `Bitmap`, qui le détruit.
        let hbitmap = unsafe { factory.GetImage(size, flags)? };
        read_bitmap(&Bitmap(hbitmap.0))
    };
    // Miniature : celle du fichier si le système en a une, sinon l'icône, réduite pour
    // tenir dans le carré (les côtés peuvent différer). Refusée (raccourci, fichier
    // OneDrive pas encore téléchargé…) : l'icône seule.
    if thumbnail {
        match image(SIIGBF_RESIZETOFIT) {
            Ok(icon) => return Ok(icon),
            Err(e) => log::debug!("miniature de {} : {e:#}", path.display()),
        }
    }
    image(SIIGBF_ICONONLY)
}

fn is_link(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
}

/// Raccourci `.lnk` ouvert en lecture.
fn load_link(path: &Path) -> Result<IShellLinkW> {
    let name = wide(&shell_path(&path.to_string_lossy()));
    // SAFETY: appels COM documentés (lecture d'un raccourci) ; le nom est terminé par
    // un zéro et vit pendant l'appel.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        file.Load(PCWSTR(name.as_ptr()), STGM_READ)?;
        Ok(link)
    }
}

/// Élément visé par un raccourci.
fn link_target(link: &IShellLinkW) -> Result<Pidl> {
    // SAFETY: élément rendu par le raccourci, confié à `Pidl` qui le libère.
    let target = Pidl(unsafe { link.GetIDList()? });
    if target.0.is_null() {
        bail!("raccourci sans cible");
    }
    Ok(target)
}

/// Icône d'un raccourci `.lnk`, lue dans le raccourci : l'icône qu'il désigne, sinon
/// celle de sa cible. Le Shell rend parfois l'icône générique d'un fichier inconnu
/// pour un raccourci dont il ne lit pas le contenu (fichier OneDrive libéré de
/// l'appareil, par exemple) ; ouvrir le raccourci retrouve la bonne.
fn link_icon(path: &Path, side: i32) -> Result<IconImage> {
    let link = load_link(path)?;
    let mut location = [0u16; 1024];
    let mut index = 0i32;
    // SAFETY: tampon et index locaux.
    unsafe { link.GetIconLocation(&mut location, &mut index)? };
    let location = from_wide(&location);
    if !location.is_empty() {
        let file = expand_env(&location, |var| std::env::var(var).ok());
        match extract_icon(&file, index, side) {
            Ok(icon) => return Ok(icon),
            Err(e) => log::debug!("icône désignée par {} : {e:#}", path.display()),
        }
    }
    let target = link_target(&link)?;
    // SAFETY: élément absolu valide, gardé en vie par `target` pendant l'appel.
    let factory: IShellItemImageFactory = unsafe { SHCreateItemFromIDList(target.0)? };
    let size = SIZE { cx: side, cy: side };
    // SAFETY: méthode de l'objet créé ci-dessus ; le bitmap rendu est confié à
    // `Bitmap`, qui le détruit.
    let hbitmap = unsafe { factory.GetImage(size, SIIGBF_ICONONLY)? };
    read_bitmap(&Bitmap(hbitmap.0))
}

/// Dossier de travail pour ouvrir `path`, comme un double-clic dans l'Explorateur :
/// pour un raccourci, celui qu'il désigne, sinon le dossier de sa cible ; pour un
/// fichier, son dossier. Sans lui, un script (`.bat`) partirait du dossier courant de
/// Tidy et ne trouverait pas ses fichiers.
pub fn working_dir(path: &Path) -> Option<PathBuf> {
    if is_link(path) {
        match link_dir(path) {
            Ok(dir) => return Some(dir),
            Err(e) => log::debug!("dossier de travail de {} : {e:#}", path.display()),
        }
    }
    path.parent().map(Path::to_path_buf)
}

/// Dossier de travail d'un raccourci : le sien, sinon celui de sa cible.
fn link_dir(path: &Path) -> Result<PathBuf> {
    // Appelé depuis le fil d'ouverture, éphémère : session COM refermée à la fin.
    let _com = ComGuard::init();
    let link = load_link(path)?;
    let mut dir = [0u16; 1024];
    // SAFETY: tampon local.
    unsafe { link.GetWorkingDirectory(&mut dir)? };
    let dir = from_wide(&dir);
    if !dir.is_empty() {
        let dir = expand_env(&dir, |var| std::env::var(var).ok());
        return Ok(PathBuf::from(dir));
    }
    let target = link_target(&link)?;
    // SAFETY: élément absolu valide, gardé en vie par `target` pendant l'appel.
    let item: IShellItem = unsafe { SHCreateItemFromIDList(target.0)? };
    // SAFETY: chaîne allouée par le Shell, copiée puis libérée une fois.
    let text = unsafe {
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        text?
    };
    let parent = Path::new(&text).parent().context("cible sans dossier")?;
    Ok(parent.to_path_buf())
}

/// Icône rendue par le système, détruite à la fin.
struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: icône créée pour nous par SHDefExtractIconW, détruite une fois.
        unsafe { DestroyIcon(self.0) };
    }
}

/// Icône n° `index` du fichier `file` (exécutable, DLL, `.ico`), à `side` pixels.
fn extract_icon(file: &str, index: i32, side: i32) -> Result<IconImage> {
    let name = wide(file);
    let mut hicon: HICON = std::ptr::null_mut();
    // SAFETY: nom terminé par un zéro ; une seule icône demandée (la petite est nulle),
    // confiée aussitôt à `Icon`.
    let result = unsafe {
        SHDefExtractIconW(
            name.as_ptr(),
            index,
            0,
            &mut hicon,
            std::ptr::null_mut(),
            side as u32,
        )
    };
    if result != 0 || hicon.is_null() {
        bail!("icône {index} de {file} introuvable (0x{result:08X})");
    }
    icon_pixels(&Icon(hicon))
}

/// Pixels d'une icône, en RGBA non prémultiplié. Une icône sans canal alpha prend la
/// transparence de son masque.
fn icon_pixels(icon: &Icon) -> Result<IconImage> {
    // SAFETY: structure de sortie sans pointeur à respecter : des zéros sont valides.
    let mut info: ICONINFO = unsafe { std::mem::zeroed() };
    // SAFETY: icône valide ; les bitmaps rendus sont confiés à `Bitmap` juste après.
    if unsafe { GetIconInfo(icon.0, &mut info) } == 0 {
        bail!("icône illisible");
    }
    let mask = Bitmap(info.hbmMask);
    if info.hbmColor.is_null() {
        bail!("icône monochrome");
    }
    let color = Bitmap(info.hbmColor);
    let mut image = read_bitmap(&color)?;
    if let Ok(mask) = read_bitmap(&mask)
        && mask.rgba.len() == image.rgba.len()
    {
        apply_icon_mask(&mut image.rgba, &mask.rgba);
    }
    Ok(image)
}

// --- Menu contextuel ------------------------------------------------------------

thread_local! {
    /// Menu du Shell ouvert sur ce thread : ses sous-menus (« Ouvrir avec »,
    /// « Envoyer vers ») se remplissent par des messages qu'il faut lui relayer.
    static OPEN_MENU: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

/// Sous-classe posée le temps du menu : relaie au Shell les messages de ses sous-menus.
unsafe extern "system" fn relay_menu_messages(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _id: usize,
    _data: usize,
) -> isize {
    if matches!(
        msg,
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
    ) && let Some(menu) = OPEN_MENU.with(|m| m.borrow().clone())
    {
        if let Ok(menu3) = menu.cast::<IContextMenu3>() {
            let mut result = windows::Win32::Foundation::LRESULT(0);
            // SAFETY: message reçu du système, relayé tel quel au menu du Shell.
            if unsafe {
                menu3.HandleMenuMsg2(msg, WPARAM(wparam), LPARAM(lparam), Some(&mut result))
            }
            .is_ok()
            {
                return result.0;
            }
        } else if let Ok(menu2) = menu.cast::<IContextMenu2>() {
            // SAFETY: idem.
            if unsafe { menu2.HandleMenuMsg(msg, WPARAM(wparam), LPARAM(lparam)) }.is_ok() {
                return 0;
            }
        }
    }
    // SAFETY: on rend la main à la procédure d'origine, avec les mêmes arguments.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// Menu Windows créé pour l'occasion, détruit à la fin.
struct PopupMenu(windows_sys::Win32::UI::WindowsAndMessaging::HMENU);

impl Drop for PopupMenu {
    fn drop(&mut self) {
        // SAFETY: menu créé par CreatePopupMenu, détruit une fois.
        unsafe { DestroyMenu(self.0) };
    }
}

/// Sous-classe de relais retirée à la fin, même en cas d'erreur.
struct Relay(windows_sys::Win32::Foundation::HWND);

impl Drop for Relay {
    fn drop(&mut self) {
        OPEN_MENU.with(|m| m.borrow_mut().take());
        // SAFETY: retire la sous-classe posée par `show_menu` sur la même fenêtre.
        unsafe { RemoveWindowSubclass(self.0, Some(relay_menu_messages), MENU_SUBCLASS_ID) };
    }
}

fn key_down(key: u16) -> bool {
    // SAFETY: simple lecture de l'état du clavier.
    unsafe { GetKeyState(i32::from(key)) < 0 }
}

/// Menu contextuel de l'Explorateur pour ces éléments, sous la souris.
pub fn show_menu(window_title: &str, paths: &[PathBuf]) -> Result<bool> {
    if paths.is_empty() {
        return Ok(false);
    }
    let _ole = Ole::init()?;
    let hwnd = owner(window_title)?;
    let pidls = pidls(paths)?;
    // Éléments d'un même dossier (cas des boîtes : le bureau) : objet d'interface du
    // dossier parent, comme l'Explorateur.
    // SAFETY: tableau d'éléments valide ; renvoie un menu COM ou une erreur.
    let menu: IContextMenu =
        unsafe { item_array(&pidls)?.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)? };
    // SAFETY: création d'un menu vide, confié à `PopupMenu`.
    let popup = PopupMenu(unsafe { CreatePopupMenu() });
    if popup.0.is_null() {
        bail!("menu impossible à créer");
    }
    let mut flags = CMF_NORMAL;
    if key_down(VK_SHIFT) {
        // Maj : entrées étendues (« Copier en tant que chemin d'accès »…), comme
        // l'Explorateur.
        flags |= CMF_EXTENDEDVERBS;
    }
    // SAFETY: menu vide valide ; le Shell y ajoute ses entrées entre nos bornes.
    unsafe { menu.QueryContextMenu(HMENU(popup.0), 0, FIRST_COMMAND, LAST_COMMAND, flags) }
        .ok()
        .context("entrées du menu du Shell indisponibles")?;

    let mut cursor = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    // SAFETY: sortie locale.
    unsafe { GetCursorPos(&mut cursor) };
    OPEN_MENU.with(|m| *m.borrow_mut() = Some(menu.clone()));
    // SAFETY: fenêtre de ce thread ; la sous-classe est retirée par `Relay`.
    unsafe { SetWindowSubclass(hwnd.0, Some(relay_menu_messages), MENU_SUBCLASS_ID, 0) };
    let relay = Relay(hwnd.0);
    // SAFETY: fenêtre et menu valides ; la fenêtre au premier plan ferme le menu quand
    // on clique ailleurs (KB135788), le message vide qui suit le confirme.
    let command = unsafe {
        if SetForegroundWindow(hwnd.0) == 0 {
            // Le menu s'ouvre quand même, mais un clic ailleurs risque de ne pas le
            // fermer.
            log::info!("menu du Shell : Windows refuse le premier plan à la boîte");
        }
        let command = TrackPopupMenuEx(
            popup.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            hwnd.0,
            std::ptr::null(),
        );
        PostMessageW(hwnd.0, WM_NULL, 0, 0);
        command
    };
    drop(relay);
    if command <= 0 {
        // Menu fermé sans choix.
        return Ok(true);
    }
    let offset = (command as u32 - FIRST_COMMAND) as usize;
    // ASYNCOK : la commande peut se poursuivre sur un fil de l'extension qui la
    // traite, sans retenir le fil de l'interface (et ses boîtes) jusqu'à la fin.
    let mut mask = CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE | CMIC_MASK_ASYNCOK;
    // État des touches au moment du choix, pas à l'ouverture du menu. Jamais Maj pour
    // « Supprimer » : Maj transmise rendrait la suppression définitive ; Tidy ne passe
    // que par la corbeille.
    let delete = verb_of(&menu, offset).is_some_and(|v| is_delete_verb(&v));
    if key_down(VK_SHIFT) && !delete {
        mask |= CMIC_MASK_SHIFT_DOWN;
    }
    if key_down(VK_CONTROL) {
        mask |= CMIC_MASK_CONTROL_DOWN;
    }
    let invoke = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: mask,
        hwnd,
        // MAKEINTRESOURCE : numéro de la commande à la place d'un verbe.
        lpVerb: PCSTR(offset as *const u8),
        lpVerbW: PCWSTR(offset as *const u16),
        nShow: SW_SHOWNORMAL,
        ptInvoke: POINT {
            x: cursor.x,
            y: cursor.y,
        },
        ..Default::default()
    };
    // SAFETY: structure complète, `cbSize` annonce la version étendue ; les verbes sont
    // des numéros (pas des pointeurs) comme le permet MAKEINTRESOURCE.
    let result = unsafe {
        menu.InvokeCommand((&invoke as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>())
    };
    match result {
        Err(e) if e.code().0 == CANCELLED => Ok(true),
        Err(e) => Err(e).context("commande du menu du Shell"),
        Ok(()) => Ok(true),
    }
}

/// Verbe (nom stable, comme « delete ») de la commande n° `offset` du menu, s'il en a.
fn verb_of(menu: &IContextMenu, offset: usize) -> Option<String> {
    let mut buf = [0u16; 64];
    // SAFETY: tampon local de `buf.len()` caractères UTF-16 ; avec GCS_VERBW, le Shell
    // y écrit une chaîne terminée par un zéro (le type PSTR est celui de l'API).
    unsafe {
        menu.GetCommandString(
            offset,
            GCS_VERBW,
            None,
            PSTR(buf.as_mut_ptr().cast()),
            buf.len() as u32,
        )
    }
    .ok()?;
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Verbe de suppression du Shell (corbeille, ou définitive avec Maj).
fn is_delete_verb(verb: &str) -> bool {
    verb.eq_ignore_ascii_case("delete")
}

// --- Glisser-déposer ------------------------------------------------------------

/// Objet de données du Shell pour ces éléments (comme un glisser depuis
/// l'Explorateur) : fichiers, chemins, image de glisser.
fn data_object(pidls: &[Pidl]) -> Result<IDataObject> {
    // SAFETY: tableau d'éléments valide.
    let from_array = item_array(pidls)
        .and_then(|array| Ok(unsafe { array.BindToHandler(None::<&IBindCtx>, &BHID_DataObject)? }));
    match from_array {
        Ok(data) => Ok(data),
        Err(e) => {
            // Éléments de dossiers différents : objet de données relatif au bureau
            // (racine du Shell), qui accepte des éléments absolus.
            log::debug!("objet de données par tableau refusé ({e:#}), repli");
            let raw = raw_pidls(pidls);
            // SAFETY: éléments absolus valides pendant l'appel ; dossier nul = racine.
            Ok(unsafe { SHCreateDataObject(None, Some(&raw), None::<&IDataObject>)? })
        }
    }
}

/// Signale à la fenêtre que le bouton est relâché : la boucle du glisser-déposer a
/// gardé le relâchement pour elle, sans lui, egui croirait le bouton toujours enfoncé.
fn release_button(hwnd: windows_sys::Win32::Foundation::HWND) {
    let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    // SAFETY: sorties locales ; fenêtre de ce thread.
    unsafe {
        GetCursorPos(&mut p);
        ScreenToClient(hwnd, &mut p);
    }
    // MAKELPARAM : coordonnées signées sur 16 bits.
    let lparam = ((p.y as i16 as u16 as u32) << 16 | p.x as i16 as u16 as u32) as isize;
    // SAFETY: message posté (pas d'attente) à une fenêtre de ce processus.
    unsafe { PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam) };
}

/// Source du glisser : celle du Shell par défaut (relâcher = déposer, Échap =
/// annuler), sauf pour des éléments du bureau lâchés sur le bureau. L'Explorateur y
/// verrait un fichier déplacé vers son propre dossier et répondrait qu'il existe déjà :
/// le dépôt est annulé, et le point du lâcher noté pour que Tidy rende lui-même les
/// éléments au bureau.
#[windows_core::implement(IDropSource)]
struct DropSource {
    /// Tous les éléments glissés sont des éléments du bureau.
    from_desktop: bool,
    /// Point du lâcher sur le bureau (pixels physiques), si le dépôt y a été annulé.
    on_desktop: Rc<Cell<Option<windows_sys::Win32::Foundation::POINT>>>,
    /// La boucle du glisser a-t-elle vu le bouton enfoncé au moins une fois ? Sinon, un
    /// bouton relevé n'est pas un lâcher : il l'était déjà avant la boucle.
    seen_down: Cell<bool>,
}

/// Le bouton principal de la souris est-il **physiquement** enfoncé ? L'état vu par
/// les messages peut rester « enfoncé » si une autre boucle (déplacement ou
/// redimensionnement d'une fenêtre par le système) a avalé le relâchement.
fn primary_button_down() -> bool {
    // SAFETY: lectures d'état du système, sans pointeur.
    unsafe {
        // Boutons inversés (gaucher) : le bouton principal est le droit physique.
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(i32::from(key)) as u16 & 0x8000 != 0
    }
}

impl IDropSource_Impl for DropSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if keys.contains(MK_LBUTTON) {
            // Bouton relâché sans que le glisser l'ait vu : sans ce garde-fou, le
            // glisser garderait toute la souris (plus aucun clic, même sur la barre des
            // tâches) jusqu'à Échap. Annulé plutôt que déposé : rien n'est déplacé là
            // où l'utilisateur n'a pas lâché.
            if !primary_button_down() {
                log::info!("glisser-déposer : bouton relâché sans être vu, glisser annulé");
                return DRAGDROP_S_CANCEL;
            }
            self.seen_down.set(true);
            return S_OK;
        }
        // Bouton jamais vu enfoncé : relâché avant même la boucle. Annulé plutôt que
        // déposé là où se trouve la souris.
        if !self.seen_down.get() {
            log::info!("glisser-déposer : bouton jamais vu enfoncé, glisser annulé");
            return DRAGDROP_S_CANCEL;
        }
        if self.from_desktop {
            let mut p = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
            // SAFETY: sortie locale.
            unsafe { GetCursorPos(&mut p) };
            if desktop::is_desktop_at(p) {
                self.on_desktop.set(Some(p));
                return DRAGDROP_S_CANCEL;
            }
        }
        DRAGDROP_S_DROP
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Tous ces chemins sont-ils des éléments du bureau (de l'utilisateur ou public) ?
fn all_on_desktop(paths: &[PathBuf]) -> bool {
    let dirs = tidy_core::store::desktop_dirs();
    let same = |a: &Path, b: &Path| {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    };
    paths.iter().all(|path| {
        path.parent()
            .is_some_and(|parent| dirs.iter().any(|d| same(d.as_path(), parent)))
    })
}

/// Glisser-déposer de ces fichiers vers une autre fenêtre (Explorateur, appli). Rend
/// la main quand l'utilisateur lâche (ou annule avec Échap).
pub fn start_drag(window_title: &str, paths: &[PathBuf]) -> Result<FileDragEnd> {
    if paths.is_empty() {
        return Ok(FileDragEnd::Unavailable);
    }
    let _ole = Ole::init()?;
    let hwnd = owner(window_title)?;
    // Bouton déjà relâché (glisser décidé trop tard, ou relâchement avalé par une autre
    // boucle) : ne pas lancer la boucle du glisser, qui prendrait toute la souris. La
    // fenêtre apprend quand même le relâchement.
    if !primary_button_down() {
        log::info!("glisser-déposer non lancé : bouton déjà relâché");
        release_button(hwnd.0);
        return Ok(FileDragEnd::Done);
    }
    let pidls = pidls(paths)?;
    let data = data_object(&pidls)?;
    // Encore une fois, juste avant la boucle : préparer les éléments (Shell, réseau,
    // OneDrive) a pu prendre le temps d'un relâchement.
    if !primary_button_down() {
        log::info!("glisser-déposer non lancé : bouton relâché pendant la préparation");
        release_button(hwnd.0);
        return Ok(FileDragEnd::Done);
    }
    let on_desktop = Rc::new(Cell::new(None));
    let source: IDropSource = DropSource {
        from_desktop: all_on_desktop(paths),
        on_desktop: on_desktop.clone(),
        seen_down: Cell::new(false),
    }
    .into();
    // La cible choisit : déplacer (même disque), copier ou créer un raccourci. Tidy ne
    // supprime jamais rien après coup (un « déplacement optimisé » est fait par la
    // cible elle-même).
    let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
    // SAFETY: objet de données et source valides pendant l'appel ; image de glisser
    // fournie par le Shell. Boucle modale sur ce thread.
    let result = unsafe { SHDoDragDrop(Some(hwnd), &data, &source, allowed) };
    release_button(hwnd.0);
    if let Some(p) = on_desktop.get() {
        log::debug!("glisser-déposer lâché sur le bureau : rendu par Tidy");
        return Ok(FileDragEnd::OnDesktop(screens::to_points(p)));
    }
    let effect = result.context("glisser-déposer du Shell")?;
    log::debug!("glisser-déposer terminé (effet {})", effect.0);
    Ok(FileDragEnd::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_verb_is_recognised() {
        assert!(is_delete_verb("delete"));
        assert!(is_delete_verb("Delete"));
        assert!(!is_delete_verb("rename"));
        assert!(!is_delete_verb("cut"));
    }
}
