# Tests manuels Windows · corrections de la relecture (lot L)

Sur un vrai PC Windows 10/11, avec le `tidy.exe` de la CI. Pour un essai à part :
`$env:TIDY_DATA_DIR = "$env:TEMP\tidy-l"` et `$env:TIDY_DESKTOP_DIR = "$env:TEMP\bureau-l"`
(dossier créé avant, avec quelques fichiers), dans chaque console qui lance `tidy.exe`.
Journaux : `<données>\logs\`.

## Démarrage du bureau (point 1)
- [ ] Une boîte avec une règle (par exemple « Images »), Tidy arrêté ; copier trois images dans le bureau d'essai, puis lancer Tidy : les trois images arrivent dans la boîte dès que le bureau s'affiche (rattrapage de la surveillance), sans relance.
- [ ] Fenêtre principale > Dispositions : restaurer une disposition juste après « Boîtes activées » (menu de la zone de notification : désactiver puis réactiver) : la disposition est bien appliquée quand le bureau apparaît.
- [ ] Journal de l'agent : pas d'erreur « commande du bureau perdue ».

## Agendas ICS (point 2)
- [ ] Widget Calendrier, ajouter un agenda `https://…` : il se charge ; `desktop.json` et les fichiers de `snapshots\` ne contiennent pas l'adresse (chercher un morceau de l'adresse secrète), seulement l'hôte.
- [ ] Gestionnaire d'identifiants Windows > Informations d'identification Windows : une entrée « Tidy » / `ics-<identifiant>` par agenda.
- [ ] Une adresse `http://…` est refusée (message « Adresse refusée… »).
- [ ] Retirer l'agenda (icône corbeille) : son entrée disparaît du gestionnaire d'identifiants.
- [ ] Ancien `desktop.json` avec une adresse en clair (version précédente) : au premier affichage, l'adresse passe dans le gestionnaire d'identifiants et disparaît de `desktop.json` ; l'agenda s'affiche toujours.

## Dialogue entre processus et instance unique (points 3 et 4)
- [ ] `type "$env:APPDATA\Tidy\data\tidy.sock"` (ou le dossier d'essai) : deux lignes, le port puis un jeton de 64 caractères hexadécimaux, différent à chaque lancement de l'agent.
- [ ] Depuis PowerShell : `$c = New-Object Net.Sockets.TcpClient('127.0.0.1', <port>); $s = $c.GetStream(); $w = New-Object IO.StreamWriter($s); $w.WriteLine('{"type":"quit"}'); $w.Flush()` : Tidy **ne s'arrête pas** (connexion fermée, « connexion refusée : jeton absent ou faux » dans le journal).
- [ ] `tidy.exe --quit`, `--toggle-desktop`, la fenêtre principale, la recherche, les widgets, le fond animé : tout marche comme avant (ils présentent le jeton).
- [ ] Lancer `tidy.exe` une deuxième fois : la fenêtre principale du premier s'ouvre, pas de deuxième icône dans la zone de notification.
- [ ] Tidy arrêté brutalement (Gestionnaire des tâches), un autre programme écoute sur l'ancien port (par exemple `python -m http.server <port>`), relancer Tidy : il démarre normalement.

## Boîtes désactivées (point 5)
- [ ] Boîte privée déverrouillée, un fichier ouvert et modifié, puis menu de la zone de notification > désactiver les boîtes : le bureau disparaît après quelques secondes au plus ; au déverrouillage suivant, la modification est gardée ; plus de copie en clair dans `vault\open.noindex\`.

## Coffre (points 6 et 7)
- [ ] Ouvrir un fichier de la boîte privée, puis le renommer dans la boîte : refusé, message « … a été ouvert depuis la boîte privée : ferme-le, verrouille la boîte, puis recommence ». Même chose pour « Mettre à la corbeille ».
- [ ] Après verrouillage puis déverrouillage : renommage et corbeille marchent.
- [ ] Sortir un élément du coffre vers le bureau alors qu'un fichier du même nom y est : l'élément arrive sous un autre nom (« … (2) »), l'existant est intact.
- [ ] Renommer un élément d'une boîte en changeant seulement la casse (`photo.JPG` → `photo.jpg`) : marche.

## Fenêtre principale (point 8)
- [ ] Widgets : écrire dans une note, puis tout de suite (fenêtre principale ouverte) cliquer « Geler » puis « Exclure du masquage rapide » sur ce widget : le texte, la place et la taille du widget ne reviennent pas en arrière.
- [ ] Dispositions > « Réinitialiser les autres résolutions » après avoir déplacé une boîte : la boîte reste où elle est.

## Fonds d'écran (points 9, 14, 18)
- [ ] Premier fond posé par Tidy : `wallpaper-original.json` existe avant que le fond change ; « Rendre le fond d'origine » le rend.
- [ ] Fonds désactivés : l'agent ne se réveille plus pour les fonds (Gestionnaire des tâches > Détails : colonne « Changements de contexte » quasi immobile pour l'agent).
- [ ] Vidéo en pause (plein écran d'une autre appli) : le processus `tidy.exe --wallpaper` ne consomme plus rien (processeur 0 %).
- [ ] Deux écrans, un fond « le même partout », puis choisir un autre fond pour l'écran 1 seulement : l'écran 2 garde son fond (même vidéo : elle continue).
- [ ] Bibliothèque de plus de 100 fonds : la page Fonds d'écran défile sans à-coups ; mémoire de la fenêtre principale stable en défilant.

## Icônes et arrêt (points 10 et 11)
- [ ] Icônes rangées masquées, `icon-stash.json` supprimé à la main, puis `tidy.exe --restore-desktop` : les icônes reviennent à des places libres visibles (« … icône(s) hors de l'écran ramenée(s) »).
- [ ] Faire planter le bureau trois fois en une minute (Gestionnaire des tâches > Fin de tâche sur `tidy.exe --desktop`) : les icônes rangées reviennent et ne sont plus remasquées (ajouter un fichier au bureau ensuite : il reste visible).
- [ ] « Quitter » pendant que la boîte privée verrouille un gros fichier modifié : la souris reste fluide pendant l'arrêt.
- [ ] Mettre à la corbeille un gros dossier depuis une boîte : la souris reste fluide.

## Divers (points 12 à 21)
- [ ] Recherche : copier 500 fichiers d'un coup dans Documents : la recherche les trouve, l'agent ne monte pas longtemps à 100 % d'un cœur.
- [ ] Note : taper un mot puis quitter Tidy aussitôt (moins d'une seconde) : le mot est dans la note au redémarrage.
- [ ] Menu natif d'un fichier dans une boîte, Maj enfoncée en cliquant « Supprimer » : le fichier va à la Corbeille (pas de suppression définitive).
- [ ] Search Mini : une recherche qui échoue (agent arrêté) ne laisse pas le texte tapé dans `logs\`.
- [ ] Rangement > « Tout annuler » : un instantané « avant restauration » apparaît dans Dispositions ; le restaurer rend le rangement.
- [ ] Verrouiller la session (Win+L) puis la rouvrir : la boîte privée suit le réglage de verrouillage comme avant.
- [ ] Calendrier avec un rappel à 5 minutes, relancer Tidy pendant ces 5 minutes : un seul rappel.
- [ ] Calendrier en erreur (réseau coupé), cliquer plusieurs fois « Réessayer » : un seul chargement (journal).
- [ ] Chat IA : « Arrêter » pendant que la réponse arrive, ou avant qu'elle commence : l'arrêt est immédiat (« Arrêté »).

## Éléments système et boîte cachée (27/11)
- [ ] Menu ☰ d'une boîte > « Ajouter un élément système » > Corbeille : la Corbeille apparaît dans la boîte et son icône disparaît du bureau de Windows.
- [ ] Double-clic sur la Corbeille dans la boîte : elle s'ouvre ; clic droit : menu de Windows avec « Vider la Corbeille ».
- [ ] Renommer ou « Mettre à la corbeille » la Corbeille depuis la boîte : refusé avec un message.
- [ ] Glisser la Corbeille d'une boîte à une autre : elle change de boîte.
- [ ] Recocher la Corbeille dans le menu : elle quitte la boîte et revient sur le bureau.
- [ ] Même chose avec « Ce PC ».
- [ ] Menu ☰ > « Cacher la boîte » : la boîte disparaît, ses fichiers restent masqués du bureau de Windows.
- [ ] Fenêtre principale > Boîtes : la boîte porte « cachée » ; l'interrupteur « Boîte cachée » la fait revenir.
- [ ] Une boîte cachée avec un raccourci : le raccourci la montre un moment, puis elle se cache à nouveau.
- [ ] « Ranger ici… » vers une boîte cachée : les nouveaux fichiers de ces catégories y vont et disparaissent du bureau.

## Retours du 01/12 : Corbeille, icônes qui reviennent, colonnes, lenteurs
- [ ] Glisser la Corbeille du bureau de Windows sur une boîte : elle entre dans la boîte et son icône quitte le bureau (même chose avec « Ce PC »).
- [ ] Glisser une icône du bureau sur une autre icône du bureau, ou vers une autre appli : rien n'arrive dans les boîtes.
- [ ] Menu ☰ > « Ajouter un élément système » > Corbeille : l'icône quitte bien le bureau. Sinon, joindre le journal (lignes « icônes rangées » et « éléments système vus… »).
- [ ] Ranger des fichiers, puis F5 sur le bureau, nouveau fichier sur le bureau ou changement de résolution : les icônes rangées qui reviennent à l'écran disparaissent d'elles-mêmes en quelques secondes, sans glisser quoi que ce soit.
- [ ] Vue en liste, menu ☰ > Affichage : « Afficher la taille », « … la date de modification », « … le type » ; chaque colonne apparaît ou disparaît, et se cache d'elle-même si la boîte est étroite.
- [ ] Ancienne boîte en liste : la taille reste affichée comme avant.
- [ ] Bouger la souris vite au-dessus de plusieurs boîtes (et ailleurs) : pas de saccade de la souris, y compris sur un PC modeste.

## Retours du 01/12 (suite) : sortir d'une boîte, icônes qui reviennent, logos
- [ ] Glisser un fichier ou un raccourci d'une boîte sur le bureau : aucun message « existe déjà » ; il quitte la boîte et son icône réapparaît là où on l'a lâché.
- [ ] Même chose avec plusieurs éléments sélectionnés : ils reviennent les uns sous les autres.
- [ ] Glisser la Corbeille d'une boîte sur le bureau : elle quitte la boîte et revient sur le bureau.
- [ ] Glisser un fichier d'une boîte vers un dossier de l'Explorateur ou une autre boîte : comportement inchangé (déplacé, copié ou rangé).
- [ ] Glisser un fichier d'un portail sur le bureau : l'Explorateur le déplace ou le copie comme avant.
- [ ] Déplacer une icône sur le bureau de Windows : si des icônes rangées réapparaissent, elles disparaissent en une à deux secondes (journal : « icônes rangées : N masquées »).
- [ ] Raccourcis Word, Visio… (bureau public compris) dans une boîte : leur logo s'affiche, au plus tard après une vingtaine de secondes. Sinon, joindre les lignes « icône de … » du journal.
- [ ] Fenêtre principale > Boîtes : l'interrupteur « Boîte cachée » est à côté de la corbeille, sans déplier la carte ; il cache et montre la boîte.
- [ ] Redimensionner une boîte par un bord où des icônes touchent le bord (bas, côtés) : la boîte change de taille, aucune icône n'est sélectionnée ni glissée, et le clic suivant marche sans Échap.
- [ ] Raccourcis Word, Excel, PowerPoint, Edge, Chrome… dans une boîte : leur vrai logo, pas la page blanche de Windows (aussi après avoir relancé Tidy).
- [ ] Redimensionner une boîte en grille par un bord ou un coin : elle grandit et rétrécit d'une colonne ou d'une ligne entière à la fois, sans colonne coupée ; ses cases restent alignées sur le bord. Même chose sur un écran à 125 % ou 150 %.
- [ ] Boîte en liste : la hauteur va de ligne en ligne, la largeur reste libre.
- [ ] Boîte avec onglets, portail, barre de titre masquée : les lignes tombent juste aussi.
- [ ] Même nom sur le bureau public et sur ton Bureau (deux « Demarrer Creo.lnk ») : les deux apparaissent ; glisser celui du bureau dans une boîte le range lui (il quitte le bureau), sans toucher à l'autre, déjà rangé ailleurs.
- [ ] Ce doublon dans une boîte : son nom s'affiche sans préfixe, son logo est le bon, il s'ouvre ; le remettre sur le bureau le fait réapparaître.
- [ ] Raccourci vers un `.bat` (avec et sans « Démarrer dans ») rangé dans une boîte : double-clic, le script tourne comme depuis le bureau (il trouve ses fichiers à côté de lui).
- [ ] Un `.bat` posé directement sur le bureau, rangé dans une boîte : il s'ouvre et part de son dossier.

## Suppression depuis une boîte

- [ ] Mettre un dossier d'une boîte à la corbeille (touche Suppr ou menu de Tidy) : il quitte la boîte et **ne réapparaît pas** sur le bureau de Windows ; il est dans la Corbeille.
- [ ] Même chose avec « Supprimer » du menu clic droit de Windows dans la boîte.
- [ ] Restaurer ce dossier depuis la Corbeille : il revient sur le bureau (ou dans sa boîte s'il y était encore noté).

## Lenteurs et blocages

- [ ] Avec une dizaine de boîtes et quelques widgets : survoler, enrouler, déplacer les boîtes reste fluide ; aucun gel de plusieurs secondes.
- [ ] Glisser une boîte d'un bout à l'autre de l'écran : elle suit la souris sans à-coups.
- [ ] Bureau avec beaucoup d'icônes : le bureau de Windows ne rame pas toutes les 5 secondes (clic droit, sélection au rectangle).
- [ ] Journal : pas de ligne « l'Explorateur a mis … ms à répondre » ; s'il y en a, la joindre.
- [ ] Mesure (si ça rame encore) : dans une invite de commandes, `set TIDY_FRAME_STATS=1`, puis lancer `tidy.exe` depuis cette invite ; joindre les lignes « images : … par seconde » du journal. Puis même chose avec `set TIDY_VSYNC=1` en plus, pour comparer.
- [ ] Glisser des éléments d'une boîte dans tous les sens (vers le bureau, une autre boîte, l'Explorateur, en lâchant pendant qu'une boîte bouge…) : après le lâcher, le clic marche partout, barre des tâches comprise, sans appuyer sur Échap.
- [ ] Si les clics se bloquent malgré tout : appuyer sur Échap (ça débloque-t-il ?), puis joindre le journal (lignes « glisser-déposer … »).
- [ ] Double-clic sur le bureau vide (masquer), rectangle tracé sur le bureau (créer une boîte), icône du bureau lâchée sur une boîte : tout marche comme avant.

## Ouverture des éléments (VPN)

- [ ] VPN branché : double-clic sur des raccourcis d'une boîte (applis locales, raccourcis vers un partage réseau, `.bat`) : chacun s'ouvre, et les boîtes restent réactives pendant que Windows lance l'appli.
- [ ] L'appli ouverte passe devant les autres fenêtres.
- [ ] Si une ouverture traîne : ligne « Windows a mis … ms » dans le journal du bureau ; la joindre avec le nom du raccourci.
- [ ] Raccourci dont le « Démarrer dans » est un lecteur ou partage réseau (`H:\`, `%HOMEDRIVE%%HOMEPATH%`, `\\serveur\…`), VPN branché puis débranché : il s'ouvre dans les deux cas ; journal : éventuellement « … dossier de travail refusée … nouvel essai sans ».
- [ ] Raccourci cassé (cible supprimée) : message « ouverture impossible » sur la boîte.

## Hauteur des boîtes

- [ ] Boîte en grille, réduite à une ligne avec 3 icônes : pas de ligne vide en dessous, pas de barre de défilement (à 100 % et à 125 % ou 150 %).
- [ ] Même chose avec 2 et 3 lignes.
- [ ] Glisser un élément dans cette boîte : une ligne de dépôt apparaît en dessous pendant le glisser, puis disparaît.
- [ ] Glisser un fichier depuis l'Explorateur sur la boîte : même chose.

## Menu du bureau et Corbeille

- [ ] Clic droit sur le bureau vide : « Ouvrir Tidy » (Windows 11 : dans « Afficher plus d'options », ou Maj + F10). Tidy lancé : sa fenêtre principale vient devant. Tidy arrêté : il démarre et l'ouvre.
- [ ] Boîtes désactivées : « Ouvrir Tidy » reste, « Créer une boîte » disparaît.
- [ ] Désinstaller : les deux entrées disparaissent du menu.
- [ ] Glisser la Corbeille du bureau sur une boîte, même juste après l'avoir cliquée pour la première fois : elle entre dans la boîte et quitte le bureau. Sinon, joindre les lignes « icônes glissées depuis le bureau » et « éléments système lâchés » du journal.
- [ ] Tracer un rectangle sur le vide du bureau qui finit sur une boîte : pas de Corbeille ajoutée par erreur ; la proposition « créer une boîte » reste comme avant.

## Stabilité Windows

Clics bloqués partout, gels : les boîtes n'ont plus de propriétaire `Progman` (files d'entrée de Tidy et de l'Explorateur séparées), un crochet du premier plan les garde visibles après Win+D.

- [ ] **Win+D** : les boîtes restent visibles par-dessus le bureau ; Win+D à nouveau : les applis reviennent **au-dessus** des boîtes.
- [ ] Clic sur le coin en bas à droite de la barre des tâches (Afficher le bureau) : même résultat.
- [ ] Après Win+D, cliquer dans une boîte, ouvrir un élément, renommer : la boîte reste visible ; puis Alt+Tab vers une appli : la boîte repasse dessous.
- [ ] Applis ouvertes, clic sur un coin vide du fond d'écran, puis clic dans une boîte à moitié cachée par une appli : la boîte **ne passe pas** devant l'appli.
- [ ] Après Win+D, créer une boîte (double-clic ou rectangle sur le bureau) : elle apparaît tout de suite, pas cachée derrière le bureau.
- [ ] Accès rapide (raccourci clavier) puis retour, avant et après Win+D : les boîtes reviennent à leur place (dessous les applis, ou visibles sur le bureau affiché).
- [ ] Widgets épinglés « au-dessus » : inchangés par Win+D et par les changements d'appli.
- [ ] Glisser des éléments d'une boîte vers l'Explorateur, vers le bureau, vers une autre boîte, puis cliquer partout (barre des tâches, menu Démarrer, autres applis) : **aucun clic bloqué**, sans Échap.
- [ ] Appuyer sur un élément d'une boîte et relâcher tout de suite en bougeant à peine (plusieurs fois, vite) : pas de glisser qui reste accroché ; journal : éventuellement « glisser-déposer non lancé » ou « bouton jamais vu enfoncé ».
- [ ] Clic droit sur un élément d'une boîte, choisir « Propriétés », « Envoyer vers », « Ouvrir avec » : les boîtes restent réactives pendant que la commande travaille.
- [ ] Vieille appli avec une boîte Ouvrir/Enregistrer « classique » (ex. : Paint de Windows 7, `regedit` → Fichier → Importer, un vieux logiciel) : double-cliquer sur un fichier et sur un vide de la liste : **aucune** boîte Tidy créée, rien de masqué.
- [ ] Explorateur lent (OneDrive en pleine synchronisation, juste après l'ouverture de session) : double-cliquer sur une icône du bureau l'ouvre, sans créer de boîte ni masquer le bureau.
- [ ] Masquer/montrer toutes les icônes (accès rapide, « tout masquer ») pendant que l'Explorateur rame : Tidy ne gèle pas.
- [ ] Déplacer une icône du bureau puis, aussitôt, cliquer dessus et tracer un rectangle à côté : l'icône est reconnue à sa nouvelle place (pas de proposition « créer une boîte » sur un appui sur l'icône).
- [ ] Raccourci dont le « Démarrer dans » est un partage réseau injoignable (VPN débranché) : il s'ouvre (journal : « nouvel essai sans »). Raccourci d'une appli qui demande les droits d'administrateur, répondre **Non** : la question ne revient pas une seconde fois.
- [ ] Fichier sans appli associée (extension inventée, ex. `essai.zzz`) dans une boîte : double-clic → Windows propose « Ouvrir avec ».
- [ ] Laisser Tidy tourner une journée (ouvrir, fermer, renommer beaucoup) : pas de ralentissement progressif.
- [ ] Si un problème de Win+D apparaît : relancer avec `$env:TIDY_WIN_DESKTOP = "owner"` (ancien réglage) pour comparer, et dire lequel marche ; joindre les journaux.

## Stabilité du bureau

Gestionnaire des tâches > Détails, colonne Processeur : le processus `tidy.exe --desktop` doit rester près de 0 % au repos.

- [ ] Au repos (rien ne bouge), 7 boîtes et 2 widgets : `tidy.exe --desktop` à 0-1 % du processeur, pas un cœur entier.
- [ ] Cacher une boîte (menu ☰ > Masquer), redémarrer Tidy : toujours près de 0 % ; son raccourci la montre bien devant les applis quelques secondes, puis elle redisparaît.
- [ ] Boîte visible, son raccourci : elle passe devant les applis, puis revient au niveau du bureau. Même chose après l'avoir masquée puis remontrée.
- [ ] OneDrive en pleine synchronisation du Bureau (ou copier/supprimer 50 fichiers d'un coup sur le bureau) : les boîtes restent fluides ; journal : au plus une ligne « icônes rangées : … » par seconde, et pas de « bureau lent (…) » qui se répète.
- [ ] Pendant cette rafale : aucune icône rangée ne revient sur le bureau (elle peut clignoter une seconde au plus).
- [ ] Glisser un élément d'une boîte sur le bureau : il y apparaît à l'endroit du lâcher, sans figer les boîtes.
- [ ] Déplacer une icône sur le bureau de Windows : les icônes rangées restent cachées (vérifiées 0,3 s puis 1,2 s après), sans à-coups.
- [ ] Fichier hors boîte supprimé puis remis par OneDrive en moins de 2 minutes : son icône garde sa place sur le bureau.
- [ ] Ranger dix éléments d'un coup par les règles (« Appliquer les règles ») : une seule écriture de `desktop.json` (date de modification), boîtes fluides.
- [ ] Glisser rapidement la barre de titre d'une boîte ou d'un widget, en relâchant très vite, plusieurs fois de suite : la fenêtre se déplace toujours ensuite. Glisser la barre au clic droit : rien ne bouge, et la boîte se déplace ensuite normalement au clic gauche.
- [ ] Agent occupé au démarrage (lancer Tidy juste après l'ouverture de session) : les commandes envoyées pendant le démarrage du bureau sont appliquées ; journal : pas de « l'agent n'a pas reçu « bureau prêt » ».
- [ ] Si ça rame encore : joindre les lignes « bureau lent (…) : … ms (dernière action traitée : …) » et « journal des icônes occupé » du journal du bureau.

## Stabilité de l'agent

Journaux : `%APPDATA%\Tidy\data\logs\` (ou le dossier de données affiché dans le diagnostic). Joindre aussi tout fichier `crash-*.txt` qui y apparaît.

- [ ] OneDrive en pause, puis reprise (bureau dans OneDrive) : aucun élément ne quitte sa boîte ni ne réapparaît dans une autre ; pas de rafale de « icônes rangées » ni d'instantanés dans le journal.
- [ ] Fichier « en ligne seulement » (nuage) : le mettre en « Libérer de l'espace » puis le rouvrir : il reste dans sa boîte. Raccourci `.lnk` ou `.url` en ligne seulement : le bureau ne le télécharge pas (pas d'icône de synchronisation qui tourne) et il garde sa boîte.
- [ ] Enregistrer un document Word ou Excel posé sur le bureau et rangé dans une boîte (Ctrl + S, plusieurs fois) : il reste dans sa boîte, à sa place.
- [ ] Supprimer un fichier rangé (Corbeille de Windows), puis le restaurer : il revient dans sa boîte d'origine.
- [ ] Renommer un fichier rangé : il garde sa boîte et sa place.
- [ ] Laisser Tidy tourner une heure en travaillant normalement : le journal de l'agent ne montre pas « instantané automatique pris » toutes les quelques secondes (au plus un par minute, et seulement quand une boîte bouge, change de nom, d'apparence ou d'onglets) ; enrouler ou dérouler une boîte n'en crée pas.
- [ ] Message répété dans le journal : une seule ligne, puis « (message précédent répété N fois) ».
- [ ] VPN coupé puis rebranché (bureau ou raccourcis sur un partage réseau) : Tidy reste réactif ; si l'agent n'arrive plus à accepter une connexion, au plus un message toutes les 10 s (« connexion impossible à accepter »), et tout repart au retour du réseau.
- [ ] Tuer l'agent (Gestionnaire des tâches, `tidy.exe` le plus ancien) : le bureau rend les icônes et s'arrête ; relancer Tidy : les boîtes et les icônes rangées reviennent comme avant.
- [ ] Tuer le processus du bureau (`tidy.exe --desktop`) 4 fois de suite : les icônes rangées reviennent sur le bureau de Windows pendant l'attente, puis les boîtes reviennent seules après 5 s, 30 s, 2 min, puis 5 min (journal : « relance du bureau dans … s »). Tidy n'abandonne jamais.
- [ ] Pendant l'une de ces attentes, débrancher ou rebrancher un écran : les boîtes reviennent aussitôt (« écrans changés : relance du bureau sans attendre »).
- [ ] Pendant une attente, changer le mode du bureau dans les Options (ou désactiver puis réactiver les boîtes) : relance immédiate.
- [ ] Fermer la session Windows avec Tidy lancé, puis la rouvrir : Tidy démarre, les icônes rangées sont de nouveau masquées et les boîtes en place, aucune icône perdue hors de l'écran (sinon : `tidy --restore-desktop` et joindre le journal).
- [ ] Ouverture de session avec les 3 écrans : Tidy démarre même si OneDrive ou les écrans ne sont pas encore prêts (journal : éventuellement « surveillance du bureau interrompue … nouvel essai », puis « surveillance du bureau : … »).
- [ ] Déplacer puis remettre le dossier Bureau (ou couper OneDrive le temps de le relancer) : la surveillance reprend seule (journal : « nouvel essai dans … s »), les nouveaux fichiers sont de nouveau rangés.
- [ ] Changer un réglage dans la fenêtre principale pendant que « Ranger ici » est utilisé sur une boîte : aucun des deux changements n'est perdu.
- [ ] Fond d'écran vidéo : au démarrage de session, le lecteur démarre (pas d'arrêt « pas de réponse » dans le journal ; au pire « état du fond : … nouvel essai »).
- [ ] Le dossier de données ne garde pas de fichiers `*.tmp-*` de plus d'une heure, ni plus de 3 copies `*.bad-*` par fichier ; `logs\` garde au plus 14 jours et 10 rapports `crash-*.txt`.

## Retours du 3 décembre

- [ ] Rester une ou deux minutes sur une autre appli, puis revenir au bureau : les boîtes gardent leurs vraies icônes (pas de pictogrammes par défaut qui se rechargent un à un).
- [ ] Changer l'icône d'un raccourci rangé (Propriétés > Changer d'icône > OK) : la boîte montre la nouvelle icône en quelques secondes, sans relancer Tidy.
- [ ] Menu ☰ > Règles > Ranger ici… : cocher puis décocher plusieurs catégories à la suite, menu ouvert ; aucun plantage, les coches suivent. Échap ou clic ailleurs le ferme.
- [ ] Cliquer une icône dans une boîte, puis le fond du bureau (ou une autre fenêtre) : l'icône n'est plus sélectionnée.
- [ ] Deux boîtes qui se chevauchent, l'une enroulée : la déplier (double-clic sur le titre ou survol avec l'enroulement automatique) la fait passer devant l'autre. Cliquer dans la boîte du dessous la fait passer devant à son tour ; les applis restent au-dessus des boîtes.
- [ ] Accès rapide puis retour : les boîtes repassent sous les applis.
- [ ] Apparence d'une boîte : « Opacité de la barre de titre » à 100 % et fond à 30 % : le titre reste plein, le fond transparent. Souris ailleurs (opacité « souris ailleurs » plus basse) : les deux baissent ensemble.
- [ ] Plus d'option « Effet verre » ; les coins arrondis n'ont plus de petit carré clair.
- [ ] Menu ☰ > Affichage > Compacter : « Vers le bas », « Vers la gauche », « Vers la droite », « Vers le haut » tassent les icônes de ce côté, sans trou, en passant à la ligne ou à la colonne suivante. « Non (cases libres) » revient aux cases libres d'avant.
- [ ] Dispositions : enregistrer « Portable » et la lier à 2 écrans, « Bureau » à 3 écrans. Débrancher un écran : quelques secondes après, « Portable » s'applique ; le rebrancher : « Bureau » revient. Lier « Portable » à 3 : « Bureau » n'est plus lié.

## Retours du 7 décembre

- [ ] Clic droit sur le bureau vide (Windows 11 : « Afficher plus d'options », ou Maj + F10) : entrée « Afficher les boîtes cachées (Tidy) ». La choisir : les boîtes cachées apparaissent. Nouveau clic droit : l'entrée s'appelle « Cacher les boîtes cachées (Tidy) » et les recache.
- [ ] Après avoir montré les boîtes cachées, relancer Tidy : elles restent montrées (le choix est gardé). Boîtes désactivées : l'entrée disparaît. Désinstaller : elle disparaît aussi.
- [ ] Trois boîtes qui se chevauchent : cliquer tour à tour dans chacune (titre, icône, vide) ; celle qu'on clique passe **toujours** devant les deux autres, même si c'était déjà la dernière cliquée.
- [ ] Puis cliquer sur le fond du bureau, passer sur une autre appli et revenir au bureau (ou Win+D deux fois) : la dernière boîte cliquée est toujours devant.
- [ ] Enrouler et dérouler une boîte plusieurs fois (double-clic sur le titre, enroulement automatique), geler et dégeler une boîte, puis Alt+Tab : **aucune** boîte de Tidy dans la liste. Dans le Gestionnaire des tâches, rien de nouveau non plus.
- [ ] Après ces enroulements, cliquer dans une autre boîte qui chevauche celle-ci : elle passe bien devant.

## Retours du 9/12 : plantage en ouvrant Dispositions
Cause : bogue d'egui (0.37 et 0.38). Quand le contenu d'une zone défilante dépasse la zone d'une fraction de point, la poignée de la barre en occupe toute la longueur, et un appui sur la barre fait planter (« min > max, or either was NaN. min = 56.8, max = 56.799988 »). Tidy cache maintenant la barre dans ce cas, pour toutes ses zones défilantes.
- [ ] Sur le PC concerné : fenêtre principale > Dispositions, plusieurs fois, en cliquant aussi sur le bord droit de la page : plus de plantage (pas de nouveau `crash-manager-*.txt` dans `logs`).
- [ ] Agrandir et rétrécir la fenêtre principale autour de la hauteur où la page tient tout juste, puis cliquer sur le bord droit : pas de plantage.
- [ ] Boîte dont le contenu tient tout juste (redimensionner par le bas) : cliquer sur le bord droit du contenu ne la fait pas planter ; une boîte bien plus pleine garde sa barre de défilement.

## Retours du 9/12 : boîtes après un débranchement d'écran
Cause : Tidy prenait pour un geste de l'utilisateur ce que fait Windows. En débranchant un écran, Windows déplace lui-même les fenêtres (souvent empilées) ; en passant d'un écran à 125 % à un écran à 100 %, il les redimensionne. Tidy enregistrait ces cadres comme des positions choisies : boîtes qui grossissent d'un branchement à l'autre, ou qui se chevauchent. Désormais, un changement de cadre n'est retenu qu'après un appui sur la boîte ; sinon la boîte reprend sa place, et une boîte sans place sur les écrans restants va à une place libre.
- [ ] Trois écrans (un à 125 %) : débrancher puis rebrancher l'écran à 125 %, cinq fois de suite : les boîtes reprennent leur place et leur taille d'avant, sans grossir.
- [ ] Débrancher un écran qui porte des boîtes : elles arrivent sur les écrans restants sans se chevaucher entre elles ni avec les autres.
- [ ] Rebrancher : chaque boîte revient à la place qu'elle avait sur cet écran.
- [ ] Déplacer et redimensionner une boîte à la souris, lentement (plus de 5 s) : la nouvelle place est gardée après un redémarrage de Tidy.
- [ ] Journal `desktop.log` : les lignes « boîte bougée par le système, remise en place » n'apparaissent qu'au moment des branchements, jamais après un geste à la souris.
