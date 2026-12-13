# Changelog

## [2.1.1] - 2026-12-13

### Prestazioni 120 Hz e I/O asincrono
- **25/25 interazioni rapide (`instant`) sotto `7,0 ms` p99** (target 120 Hz rigoroso `< 8,334 ms`, margine verde > 1,4 ms; confronti `N = 1000` campioni su stesso harness a doppio buffer e host scarico):
  - Peggior `instant` p99: **9,56 → 6,85 ms (−28,4%)**; `settings-modal-open`: **9,56 → 6,76 ms (−29,3%)**; `source-switch-tab`: **8,25 → 4,34 ms (−47,4%)**; `sort-column-natural`: **6,49 → 2,57 ms (−60,4%)**; `sort-column-numeric`: **6,36 → 2,37 ms (−62,8%)**; `header-column-move`: **5,54 → 1,67 ms (−69,8%)**; `filter-impact-change`: **6,96 → 2,37 ms (−65,9%)**; `filter-region-change`: **5,58 → 2,32 ms (−58,4%)**; `settings-commit-tz`: **5,93 → 2,02 ms (−65,9%)**; `settings-typing-keystroke`: **1,61 → 0,70 ms (−56,7%)**; `logs-panel-toggle`: **5,06 → 3,77 ms (−25,4%)**; `cold-start-first-paint`: **23,71 → 20,82 ms (−12,2%)**.
- **RAM**: picco RSS ridotto (**59,3 → 57,9 MB**, PSS di picco **55,4 → 54,0 MB**, private dirty di picco **38,6 → 36,8 MB**), RSS finale invariata (**56,2 → 56,1 MB**), zero leak live heap su 80 cicli di resize (`0,0 KB/ciclo`).
- **Rendering `tiny-skia` a 120 Hz**:
  - `ModalBackdrop`: sfondo modale suddiviso in 4 strisce disgiunte attorno alla finestra opaca con inset `1e-3`, evitando il fallback mascherato di `iced_core::Rectangle::is_within` (2,1× più lento).
  - Baking `1×` di piastra/bordo/bevel nelle immagini RGBA cachate di `NeuSurface` per bottoni, tab sorgente e `pick_list` (con bordo `ACCENT` on-demand a menu aperto); su schermi HiDPI (`2×`) resta attivo il path vettoriale. Layer per frame ridotti da `27 → 8` sul modale impostazioni, `21 → 7` sulla UI base e `19 → 5` in resize.
  - `ComboChevron` inline al posto di `stack!`, ritaglio verticale delle ombre dell'header sul clip visibile (`−27%` pixel ombra) e clamping dei separatori in `VirtualTable` per evitare il percorso mascherato.
- **Zero I/O disco sul thread UI**:
  - Persistenza `settings.json`, cache `calendar_*.json` ed export CSV/ICS spostati su `tokio::task::spawn_blocking` con coalescenza, guardie a sequenza monotona anti-race e flush sincrono garantito alla chiusura; `ui_block_p99_ms` ridotto da **4,18–4,92 ms** (fino a 28 ms sotto contesa disco) a **1,03–1,22 ms (−73/−76%)**.
- **Core in-place**:
  - `CalendarView::resort` (con tie-breaking cronologico originale deterministico) e `CalendarView::reorder_columns` in place senza ricostruire l'intera vista su ordinamento e spostamento colonne.

### Correzioni e verifiche
- Parità visiva verificata contro `v2.1.0` su 29 stati: max diff `4/255` a `1×` (buffer age 1, 2 e 3 senza frame stantii), max diff `1/255` a `2×` HiDPI, `0` pixel di leak su hover modale e rotella header.
- Clamping dei bordi superiore e inferiore in `VirtualTable` anche per scroll frazionari da touchpad; 26/26 test (`16` unit + `10` parity) verdi.

## [2.1.0] - 2026-12-10

### Prestazioni 60 Hz e RAM
- Tutte le 25 interazioni rapide restano sotto il frame da 60 Hz (p95 peggiore: **812,8 → ~10 ms**). Ordinamento, filtri, scroll e ricerca passano da 600–800 ms a 2–7 ms.
- RAM misurata con l'harness headless: RSS a riposo **59,7 → 33,7 MB**, picco **101,5 → 50,8 MB**, finale **101,2 → 40–41 MB**. Confronti finali ripetuti su **N = 1000 campioni** per interazione.
- Tabella e pannello log virtualizzati: si disegnano solo righe e colonne visibili, invece di un albero di circa 10.000 widget.
- Header della tabella in un solo widget a 2 layer, con tooltip e trascinamento delle colonne.
- Ombre neumorfiche a 8 pezzi con interno vuoto e cache LRU limitate; la card della tabella non ridisegna più 706k pixel di piastra.
- Coalescenza del damage per scroll, ordinamento e cambio sorgente.
- Albero dei widget conservato all'apertura delle impostazioni.
- Pipeline core più veloce: niente chiavi di ordinamento naturale per riga, fast path numerico senza regex, fuso locale in cache.
- 38 bandiere e chevron pre-rasterizzati in fase di build a 1× e 2× (scelti in base al fattore di scala dello schermo). Rimossa la feature `svg` di iced, insieme alla scansione dei font di sistema all'avvio.

### Correzioni
- Niente più frame vecchi a schermo dopo aver aperto o chiuso impostazioni e log, con buffer age 1, 2 e 3.
- Il modale delle impostazioni blocca clic, rotella e hover verso la tabella sottostante.
- Testo delle celle eliso sulla larghezza reale dei glifi.
- Velocità della rotella nel log allineata alla tabella.
- Limite dell'anno 1 nei fusi orari, fast path numerico con €/£/¥, cache delle ombre limitata.
- Audit completo e tre cicli di code review documentati in `ANALISI.md`.

## [2.0.0] - 2026-11-28

### Riscrittura completa in Rust nativo
- Riscrittura integrale da Python/PySide6 a **Rust** (`iced` + `tiny-skia` + `reqwest` + `zbus` + `jiff`) appoggiata al workspace condiviso `rust-suite-common` (`suite-platform`, `suite-dbus`, `suite-ui`).
- Interfaccia **Dark Neumorphism** fedele al pixel alla versione Qt Quick (`#141414`, `#ff6600`, `Noto Sans` integrato, 39 bandiere SVG embedded, `RaisedSurface` con doppia ombra gaussiana SDF e `InsetSurface` a 3 livelli).
- **Prestazioni e RAM misurate su CachyOS/KDE Wayland**:
  - Memoria reale PSS (idle): **172.3 MiB → 33.4 MiB (−80.6%)**, RSS: **210.9 → 36.7 MiB (−82.6%)**, thread OS: **23 → 6**.
  - Impronta su disco: **655.9 MiB (`.venv`) → 16.9 MiB** (singolo binario nativo, **38.8×** più leggero).
  - Pipeline core (parse, dedup, ordinamento numerico, CSV/ICS): **8.7×** più veloce; chiusura ordinata su `SIGTERM`: **113.7 → 7.3 ms (15.6×)**.
- Eliminati tutti i sottoprocessi Python per HTTP e notifiche D-Bus: cancellazione istantanea via `CancellationToken`, connessione D-Bus sessione riutilizzata, protezione doppio segnale `SIGTERM`/`SIGINT`.
- Parità totale sui dati utente esistenti (`settings.json`, cache JSON, migrazione legacy `ig_*`/`calendar_ig.json`, UID ICS compatibili, protezione formule CSV, ordinamento valori economici e fusi DST).

## [1.1.0] - 2026-09-30

### UI QML nativa
- QApplication e QQmlApplicationEngine; eliminati WebEngine, WebChannel e frontend web dopo confronto di parità su 81 combinazioni.
- Tabella e log virtualizzati, tema neumorfico compatto condiviso, Noto Sans incluso, controlli accessibili e navigazione da tastiera.
- Conservati sorgenti, filtri, ricerca, intervalli, ordinamento e riordino colonne, export, cache, notifiche, log, scorciatoie e geometria.

### Audit desktop del 29 settembre 2026
- Corrette race nel completamento refresh, modifiche involontarie alla data relative al focus, JSON eccessivamente annidati, overflow cache e avvio prematuro di processi HTTP.
- Notifiche sempre asincrone, risposta D-Bus UINT32 validata e servizio dei test corretto; riordino colonne con gesto QML interno e persistenza Python.
- Superfici uniformi, ombre calibrate nel tema, background controlli condivisi e navigazione tabella da tastiera.
- Audit documentato in `docs/AUDIT_QML.md`; 81 test locali e 9 interazioni OpenGL passate, avvio e chiusura verificati con entrambi i feed reali.

### Affidabilità
- Query, matching, salvataggi, export e notifiche fuori dal thread GUI; export dalla vista canonica Python.
- Refresh protetto fino al completamento della persistenza, errori per sorgente e disponibilità parziale esplicita.
- HTTP con scadenza totale, annullamento, limite alla risposta e Retry-After; consegna D-Bus (Jeepney) con timeout.
- Validazione robusta di fusi, minuti e timestamp; conteggio ICS effettivo, protezione CSV, notifiche confermate solo dopo consegna e memoria della policy potata.
- Timer non rimandati dagli aggiornamenti della vista; installer ripara pip e verifica QML.
- CI con compileall, Ruff, QML lint/load, RHI OpenGL, interazioni Qt e trasporto D-Bus reale su Python 3.12/3.14.

## [1.0.1] - 2026-08-25

Release di manutenzione strategica successiva alla chiusura della roadmap 1.0.

### Architettura
- stato operativo reso canonico e privato al controller tramite snapshot immutabili per sorgente;
- query combinate, matching dei probabili duplicati e policy notifiche consolidati in moduli Python dedicati;
- `CalendarBridge` riportato al ruolo di adattatore QWebChannel, senza ownership di timer o regole di dominio;
- rimosso l'EventBus globale e sostituito il flusso controller→UI con dipendenze esplicite;
- presentation HTML/CSS/JavaScript confinata in `ui/web/`, senza monkey patching o duplicate detection nel frontend;
- integrazioni native Qt/D-Bus e file dialog separate dal core.

### Affidabilità e sicurezza
- export risolto contro i dati canonici Python, accettando dal frontend solo identità e data/ora di presentazione validate;
- WebEngine reso local-only, con navigazioni HTTP(S) inoltrate al browser di sistema;
- `install.sh` rafforzato con verifica Python 3.12+, riparazione della `.venv` e controllo degli import critici;
- test riallineati alle interfacce pubbliche e aggiunta copertura per matching, notification policy ed export boundary.

### Manutenzione
- rimossa duplicazione e dead code residuo emersi dal secondo audit strategico;
- nessuna nuova feature o modifica intenzionale al comportamento utente della release 1.0.0.

## [1.0.0] - 2026-08-21

Prima release pubblica stabile di Financial Calendar.

### Dati e affidabilità
- calendari ForexFactory/Faireconomy e FXStreet, aggiornabili in modo indipendente;
- cache persistente dell'ultimo dataset valido per sorgente e avvio offline;
- conversione timezone DST-safe tramite zone IANA;
- gestione parziale quando una sorgente fallisce e l'altra rimane disponibile;
- metriche di refresh, retry e warning sul tasso di record scartati dai parser;
- fixture anonimizzate dei feed e copertura automatica dei contratti API.

### Interfaccia
- frontend HTML/CSS/JavaScript ospitato in Qt WebEngine tramite QWebChannel;
- dark neumorphism `#141414` con accent `#FF6600`;
- layout compatto automatico per finestre non massimizzate;
- ricerca locale, filtri rapidi Oggi/Domani/Prossime 24h e countdown;
- evidenziazione del prossimo evento HIGH e attenuazione degli eventi trascorsi;
- persistenza di sorgente, filtri, timezone, ordinamento, colonne e geometria finestra.

### Operatività
- vista combinata delle due sorgenti con indicazione non distruttiva dei probabili duplicati;
- notifiche desktop opzionali per eventi HIGH via Freedesktop D-Bus;
- export CSV e ICS degli eventi visibili;
- auto-refresh configurabile Manuale / 5 / 15 / 30 / 60 minuti.

### Qualità
- nessun server HTTP locale, database o framework JavaScript aggiuntivo;
- installazione locale tramite `install.sh` e `.venv`;
- CI su Python 3.12 e 3.14 con compile check, Ruff, JavaScript syntax check e suite Qt/WebEngine.
