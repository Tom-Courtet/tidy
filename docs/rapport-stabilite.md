# Rapport de stabilité (2 décembre 2026)

Relecture du code par trois spécialistes (Rust et Windows natif), en lecture seule, sur trois zones :
- le code natif Windows (`crates/tidy-platform`) ;
- le processus du bureau (`app/src/desktop`, `app/src/icons.rs`) ;
- l'agent, la communication entre processus et le stockage (`app/src/agent`, `ipc.rs`, `tidy-core`).

Chaque point a été vérifié dans le code. Aucun n'a encore été vérifié sur un PC Windows. Les gravités vont de **bloquant** (gel, plantage, clics perdus) à **instabilité** (comportement faux ou lent par moments) et **mineur**.

## 1. Bloquants

| # | Problème | Où | Effet pour l'utilisateur |
|---|---|---|---|
| B1 | Les boîtes sont des fenêtres « possédées » par la fenêtre du bureau de l'Explorateur (`Progman`). Entre deux processus, Windows **fusionne alors leurs files de saisie**. | `windows/window.rs` `make_surface` | Si Tidy ou l'Explorateur traîne un instant (OneDrive, réseau, VPN), les clics de l'autre restent bloqués. Si ça arrive pendant un appui, la souris bouge mais **aucun clic ne passe, barre des tâches comprise**. C'est la cause la plus probable de ce symptôme. |
| B2 | Une boîte cachée, jamais posée, fait redessiner le bureau à chaque image. | `desktop/mod.rs` ~2096 | Un cœur à 100 % et toutes les boîtes redessinées sans arrêt. Le PC entier rame. |
| B3 | En version finale, une panique arrête net le processus, sans trace : pas de crochet, et les journaux en tampon sont perdus. | `Cargo.toml` `panic = "abort"`, `logging.rs` | Tidy « disparaît », et le journal ne dit rien. Si c'est l'agent, rien ne le relance. |
| B4 | Le superviseur abandonne pour de bon après trois arrêts du bureau en une minute. Le bureau, lui, s'arrête s'il ne voit aucun écran. | `agent/supervisor.rs` ~279, `desktop/mod.rs` ~82 | À l'ouverture de session (écrans pas encore prêts), plus aucune boîte jusqu'à un changement de réglage. |
| B5 | Les appels à l'Explorateur (COM) n'ont aucun délai. Ils sont faits en tenant un verrou partagé entre processus, lui aussi sans délai. | `icon_stash.rs` `lock()`, `windows/icons.rs` | Si l'Explorateur ne répond plus, la synchronisation des icônes, « Appliquer les règles », la relance du bureau et l'arrêt de Tidy attendent indéfiniment. |
| B6 | « Remettre au bureau » prend ce verrou sur le fil de l'interface. | `desktop/mod.rs` ~1798 | Les boîtes se figent pendant une synchronisation lente. |
| B7 | `ShowWindow` attend l'Explorateur, sur le fil de l'agent. | `windows/desktop.rs` ~147 | Un double-clic sur le bureau pendant que l'Explorateur est occupé fige l'icône, les raccourcis et l'IPC. |

## 2. Instabilités

### Explorateur et icônes
- **I1. Trop d'appels à l'Explorateur.**
  - Une synchronisation relit toute la vue jusqu'à 3 fois, avec un appel par icône à chaque lecture.
  - Elle a lieu à chaque changement de fichier, toutes les 5 s, après chaque déplacement d'icône, et l'agent en lance une de plus en doublon (`agent/organizer.rs` ~331).
  - Le test « une icône sous l'appui ? » (ajouté aujourd'hui) fait environ 90 appels à chaque clic sur le bureau.
  - Effet : bureau Windows lent, icônes qui clignotent.
- **I2. `desktop.json` illisible un instant (antivirus) : toutes les icônes rangées sont rendues**, puis remasquées 5 s plus tard (`app/src/icons.rs` ~164, lecture tolérante).
- **I3. Le redémarrage de l'Explorateur n'est pas géré** (pas de `TaskbarCreated`). Effets :
  - les boîtes perdent leur propriétaire ;
  - l'état « icônes masquées » s'inverse ;
  - le fond animé meurt.
- **I4. Un double-clic pendant que l'Explorateur est lent est compté comme « double-clic sur le vide »** (`windows/desktop.rs` ~208). Le bureau se masque au moment où tu ouvres un fichier.
- **I5. `is_desktop` trop large** (`windows/desktop.rs` ~152) : les anciennes boîtes « Ouvrir / Enregistrer » et toute `WorkerW` sont prises pour le bureau. Dans ces boîtes de dialogue :
  - un double-clic masque tout ;
  - un rectangle propose de créer une boîte ;
  - un glisser depuis une boîte est annulé.

### Glisser-déposer et souris
- **I6. Le glisser du Shell peut démarrer bouton relâché**, si la préparation (chemins réseau) a été lente. La cible reçoit alors un dépôt non voulu (`windows/shell.rs` ~692).
- **I7. `StartDrag` envoyé trop tard** : la boîte peut ne plus se déplacer (`boxwin.rs` ~288).
- **I8. Menu clic droit du Shell : tout le travail se fait sur le fil de l'interface**, `InvokeCommand` compris, en synchrone. Un « Ouvrir » sur un raccourci réseau fige les boîtes (`windows/shell.rs` ~453).

### Fichiers, OneDrive, stockage
- **I9. Élément retiré de sa boîte quand son fichier disparaît un instant** (OneDrive, enregistrement Office). Il revient ensuite comme « nouveau » et est rangé ailleurs (`tidy-core/organize.rs` ~309, `agent/watcher.rs`).
- **I10. Instantanés automatiques en rafale.** L'empreinte compare les éléments et l'état d'interface, toutes les 5 s au plus. Chaque fichier rangé produit un instantané : c'est ce que montrent tes journaux (`tidy-core/layouts.rs` ~210).
- **I11. La surveillance du bureau meurt en silence** sur une erreur ou si le dossier disparaît, et elle n'est pas relancée (`agent/watcher.rs`).
- **I12. Lecture des raccourcis OneDrive « en ligne seulement »** : la lecture déclenche leur téléchargement, et peut bloquer si le réseau est coupé (`tidy-core/scan.rs` ~183).
- **I13. Renommage atomique sans nouvel essai.** Sous Windows, l'antivirus ou OneDrive qui tient le fichier fait échouer l'enregistrement (`store.rs` ~268).
- **I14. Un enregistrement synchrone, avec écriture forcée sur le disque, à chaque événement**, sur le fil de l'interface (`desktop/mod.rs` `save`). Les boîtes se figent pendant les rafales OneDrive.
- **I15. `UpsertBox` envoie une copie entière de la boîte, lue sur le disque.** Peut écraser un changement fait dans le bureau entre-temps, ou recréer une boîte supprimée.
- **I16. Réglages écrasés.** `config.json` est lu, modifié puis réécrit par 3 ou 4 processus, sans verrou.

### Processus et IPC
- **I17. Bureau figé jamais relancé** (aucun battement de cœur). **Bureau dont l'abonnement à l'agent échoue** : il continue seul, et les commandes de l'agent sont perdues (`supervisor.rs`, `desktop/mod.rs` ~110).
- **I18. `DesktopReady` envoyé une seule fois.** S'il échoue, les commandes restent en attente 20 s.
- **I19. Erreur d'`accept` IPC persistante** (filtre VPN ou EDR) : boucle à 100 % sans journal, et un fil par connexion sans limite (`ipc.rs` ~202).
- **I20. Fonds d'écran : l'agent attend 15 s, mais le client abandonne au bout de 5 s.** Le lecteur peut être compté comme planté (`agent/wallpaper.rs` ~107).
- **I21. Fin de session Windows non gérée** (`WM_ENDSESSION`). Effets :
  - la boîte privée n'est pas verrouillée ;
  - les icônes restent hors de l'écran dans l'Explorateur.

### Écrans
- **I22. Écrans d'échelles différentes** : coordonnées logiques qui se chevauchent, une boîte peut sauter d'écran ; position envoyée avec la mauvaise échelle (`windows/screens.rs`, `desktop/mod.rs` `move_window`).
- **I23. Chaque position de souris refait le tour des écrans et des pilotes**, 20 fois par seconde pendant un glisser.

## 3. Mineurs
- Fils COM courts sans `CoUninitialize` : petite fuite à chaque clic sur le bureau et à chaque ouverture.
- Sous-classes de fenêtre et table des pas de redimensionnement jamais nettoyées.
- Second essai d'ouverture même après un refus UAC (la demande UAC s'affiche deux fois).
- Icône glissée vite : le déplacement n'est pas signalé.
- Espacement des icônes lu avec le mauvais DPI pour « rendre au bureau ».
- Un fil par déplacement d'icône ; un seul fil pour toutes les icônes et miniatures.
- Raccourci de boîte noté « levé » même quand la fenêtre est introuvable.
- Positions des icônes hors boîte effacées sur une absence passagère.
- Lectures tolérantes par des processus qui ne sont pas l'écrivain : fichiers mis de côté en `.bad` et remplacés par un défaut ; les `.bad` s'accumulent.
- Journaux sans plafond de taille ; messages répétés toutes les 5 s.
- Données dans `%APPDATA%` (Roaming) : si ce dossier est redirigé sur le réseau, une coupure du VPN fige Tidy. À vérifier avec `echo %APPDATA%`.

## 4. Pistes plus larges
1. **Un seul fil pour parler à l'Explorateur**, avec des délais. Il garde le lien avec l'Explorateur et le recrée s'il redémarre. Règle B5, B6, I1 et la fuite COM.
2. **Une seule source de vérité** : l'état en mémoire du bureau. Les enregistrements sont regroupés et retentés, l'agent n'envoie que des commandes ciblées, et le fil des icônes reçoit l'état au lieu de relire le disque.
3. **Surveillance de bout en bout** : battement de cœur du bureau, délais croissants au lieu d'abandons, relance de l'agent.
4. **Diagnostic** : journaliser les images de plus de 200 ms, les appels à l'Explorateur de plus de 2 s, et un compteur par minute (lots, synchronisations, instantanés, relances).
5. **Mode « compatibilité »** : couper d'un coup le crochet souris, le rattachement à l'Explorateur et la vérification toutes les 5 s, pour isoler une cause en un seul essai.

## 5. Tests manuels utiles sous Windows
- OneDrive en pause, puis reprise.
- VPN coupé alors que des raccourcis réseau ou « en ligne seulement » sont sur le bureau.
- Tuer `explorer.exe` (Gestionnaire des tâches), puis Fichier > Exécuter `explorer`.
- Win+D, puis cliquer dans une boîte.
- Mettre les 3 écrans en veille, puis les réveiller.
- Tuer le bureau Tidy 4 fois de suite, puis tuer l'agent.
- Fermer la session avec Tidy ouvert.
