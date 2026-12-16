# Analisi Financial Calendar: ottimizzazioni 60 Hz / RAM (9 dicembre 2026)

Audit del branch `perf/optimize-60hz-ram` (12 commit, +3077/−602 righe) rispetto a `main` @ `367c51c` (v2.0.0). L'audit riguarda solo le nuove modifiche: rendering neumorfico, tabella, header e log virtualizzati, pipeline core e asset pre-rasterizzati.

Legenda: **[V]** = verificato (eseguito, misurato o letto riga per riga), **[S]** = sospetto, non riprodotto.

## Riassunto

1. Le ottimizzazioni funzionano: 25/25 interazioni rapide sotto i 16,6 ms e RAM quasi dimezzata. La logica core resta equivalente a `main`: 10 test di parità, il fast path numerico confrontato con la regex su 48 casi e il matching duplicati riletto riga per riga.
2. Il branch **non passava la CI**: `cargo fmt --check` e `cargo clippy -D warnings` fallivano.
3. Il confronto pixel per pixel con `main` (25 stati dell'interfaccia, ripetuto con buffer age 1, 2 e 3) ha trovato **due regressioni visive**: una cucitura chiara nell'ombra della card tabella e le bandiere non centrate. Ha trovato anche **un caso di frame vecchio rimasto a schermo** (modale delle impostazioni o pannello log) dovuto a un bug di iced 0.13, che la conservazione dell'albero dei widget rende più facile da innescare.
4. Altri difetti reali, più piccoli: il fuso `local` resta in cache per sempre, una cache delle ombre cresce senza limite, il fast path numerico non scatta mai con €/£/¥ e diverge dalla regex sul tab verticale.
5. Verdetto: **da tenere e sistemare**. Le correzioni sono piccole e mirate e non toccano le prestazioni. Il debito strutturale (gli hack sub-pixel sui layer) va rivisto quando si passa a iced 0.14.

## Cosa ho eseguito

| Passo | Esito |
| --- | --- |
| `cargo fmt --all -- --check` (come in CI) | **[V] FALLIVA**: `calendar_view.rs`, `event_matching.rs`, `header.rs`, `log_view.rs`, `mod.rs`, `neumorphic.rs` |
| `cargo clippy --all-targets -- -D warnings` (come in CI, clippy 1.100) | **[V] FALLIVA**: `build.rs:80` (`chunks_exact_to_as_chunks`), poi `collapsible_if`/`collapsible_match`, `useless_conversion`, `needless_range_loop`, `too_many_arguments` |
| `cargo test --locked` | [V] 13/13 test verdi |
| `cargo build --release --locked` | [V] OK, binario da 17 MB |
| Harness headless (`.perf-bench`, fuori da git) con modalità `shots`: 25 stati (hover, clic riga, scroll verticale e orizzontale, cambio sorgente, filtri, ordinamento, header premuto, log, impostazioni, ricerca, resize) | [V] confronto pixel per pixel `main` vs branch, sia a ridisegno completo sia incrementale (damage) |
| Emulazione swapchain con buffer age 1, 2 e 3 (prima l'harness usava un solo pixmap e non era fedele) | [V] ha rivelato il problema dei frame vecchi a schermo |
| Test isolato su `tiny-skia 0.11.4` | [V] `draw_pixmap` con x negativa copre una colonna in più (x=−4, larghezza 10 → 7 colonne invece di 6) |
| Segreti nel diff | [V] nessuno |

## Problemi trovati

| # | Gravità | File | Problema | Correzione | Stato |
| --- | --- | --- | --- | --- | --- |
| A1 | **alta** | intero diff, `build.rs:80` | La CI fallisce: formattazione e 9 lint di clippy con `-D warnings`. | `cargo fmt`, `as_chunks::<4>()`, `if` collassati, `iter().enumerate().take().skip()`, `#[allow(too_many_arguments)]` sulla funzione di raster interna | [V] corretto |
| A2 | **alta** (visiva) | `src/ui/neumorphic.rs`, disegno dell'anello a 8 pezzi | Linea chiara verticale nell'ombra sopra l'angolo in alto a sinistra della card tabella: colonna x=54, fino a +13/255. L'angolo TL parte da x=−4 e tiny-skia 0.11 lo disegna una colonna più largo, sopra la striscia superiore (doppia fusione). | Gli angoli TL/BL che partono da x negativa vengono ritagliati a sinistra (cache dedicata con 2 voci) e disegnati da x≥0 | [V] corretto, pixel-diff con `main` ≤ 8/255 |
| A3 | media (visiva) | `build.rs` | Bandiere pre-rasterizzate scalate sulla larghezza e appoggiate in alto, invece che centrate come faceva `iced::widget::svg` (`ContentFit::Contain`): spostate di 1–2 px, con una riga semitrasparente in più. | La rasterizzazione replica esattamente la pipeline di iced 0.13 (fit Contain, troncamento di dimensione e posizione, stessa scala resvg) | [V] corretto, bandiere identiche a `main` |
| A4 | media | `src/ui/mod.rs` (radice `Stack` sempre presente) + `iced_tiny_skia 0.13` `compositor::present` | Con buffer age > 1, se il damage calcolato rispetto al buffer riusato è vuoto, iced **non presenta** il frame e la finestra continua a mostrarne uno vecchio. Conservando l'albero dei widget, lo stato dopo la chiusura del modale è identico a quello prima dell'apertura. Scenario reale con age 3: clic su "Impostazioni", poi Esc senza muovere il mouse, e il modale resta disegnato. Su `main` lo stesso difetto colpisce già la chiusura del pannello Log (age 2). | Widget `PresentEpoch`: un quad trasparente di 1 px nell'origine, nel layer radice, con una larghezza che codifica un'epoca. L'epoca avanza da sola quando cambia la visibilità di modale o log e a ogni apertura di un overlay iced (pick_list, tooltip). Così il damage non è mai vuoto e il frame viene presentato. La prima versione usava un layer dedicato: costava +0,1 ms (+2,5%) sui frame con tooltip, a causa di una passata in più sulla clip mask a pieno schermo, e aggiungeva un layer a ogni frame. Con il quad il numero di layer resta uguale a iter-16 e il costo non si distingue dal rumore. Upstream è corretto in iced 0.14. | [V] corretto: nessun frame vecchio con age 1, 2 e 3 |
| A5 | media | `src/core/timezones.rs` | Il fuso `local` (`/etc/localtime`) veniva letto una sola volta (`OnceLock`): se il sistema cambia fuso con l'app aperta (`timedatectl`, viaggio), gli orari restano sbagliati fino al riavvio. Inoltre un primo errore di lettura restava in cache per sempre. | Cache con impronta (destinazione del symlink, dimensione, mtime): costa 2 `stat` invece di una lettura e un parse completi | [V] corretto, test `cached_local_zone_follows_symlink_changes` |
| A6 | bassa | `src/ui/neumorphic.rs` (`wide_caps`) | La cache dei bordi delle ombre per i controlli larghi non aveva limite: una voce per ogni altezza (per esempio il pannello log segue l'altezza della finestra), fino a 116 voci. | LRU limitata a 3 voci | [V] corretto, test `wide_caps_cache_stays_bounded_across_heights` |
| A7 | bassa | `src/core/calendar_view.rs` (`parse_economic_numeric`) | Il fast path cadeva **sempre** sulla regex in presenza di €/£/¥ (il byte di continuazione UTF-8 faceva scattare il fallback), quindi quel codice era morto. Divergeva inoltre dalla regex sul tab verticale: `"-\v5"` dava 5 invece di −5. | Copia intera dei simboli multi-byte e classe di spazi identica a `\s` ASCII | [V] corretto, 11 nuovi casi nel test di parità |
| A8 | bassa | `src/ui/table.rs` | Codice morto: `_keep_imports(Vector)` con `#[allow(dead_code)]`. | Rimosso | [V] |
| A9 | bassa | `build.rs`, `README.md` | Documentazione: "39 bandiere", ma sono 38. | Commento e README allineati | [V] |

### Trovati dalla code review (livello high) e corretti

| # | Gravità | File | Problema | Correzione | Stato |
| --- | --- | --- | --- | --- | --- |
| R1 | **alta** | `src/ui/header.rs` (`CursorMoved`) | Con la tabella scorsa in orizzontale, hover, tooltip e drop del drag usavano la `position` grezza dell'evento: lo `Scrollable` orizzontale trasla solo `cursor`. Risultato: colonna evidenziata sbagliata e colonna spostata nel posto sbagliato. | Hit-test su `cursor.position()`, come già faceva il clic | [V] corretto (verifica iced 0.13 `scrollable.rs:699`) |
| R2 | media | `src/ui/mod.rs` (`SetQuickRange(Manual)`) | Questo percorso apriva il modale senza avanzare l'epoca di A4, quindi il frame vecchio poteva restare a schermo. Lo stesso valeva per pick_list e tooltip, che si chiudono senza messaggi. | L'epoca ora è derivata automaticamente (vedi A4): nessun percorso può dimenticarla | [V] corretto: con buffer age 2 e 3 sparisce anche il tooltip che restava a schermo in `03_unhover`, presente anche su `main` |
| R3 | media | `src/ui/log_view.rs` | Il log virtualizzato troncava le righe lunghe (`Wrapping::None`), mentre su `main` andavano a capo. Errori HTTP e URL risultavano illeggibili. | Altezze per voce con somme prefisse. Solo le righe che possono superare la larghezza (byte × 12 px > larghezza, oppure `\n` o `\t`) vengono misurate con `Paragraph`, in cache per hash e larghezza. Le righe corte non costano nulla. | [V] corretto, test `long_entries_wrap_and_short_ones_stay_single_line` e confronto pixel con `main` usando un errore di 300 caratteri: stesso punto di a capo |
| R4 | media | `src/ui/table.rs` (wheel) | A fine corsa, l'inerzia della rotella passava allo `Scrollable` orizzontale esterno, che converte le righe verticali in movimento laterale, e la card saltava di lato. Su `main` la "transazione" di scroll interna la tratteneva. | Stessa transazione nel `VirtualTable`: 1,5 s, chiusa da clic, uscita del cursore o movimento dopo 100 ms | [V] corretto |
| R5 | media | `src/core/timezones.rs` | `as_second()` tronca verso zero, quindi `0000-12-31T23:59:59.5Z` passava il limite dell'anno 1. | Rifiuto esplicito dei nanosecondi negativi sul limite inferiore (`in_utc_year_range`) | [V] corretto: il test fallisce senza la correzione e passa con |
| R6 | bassa | `src/ui/mod.rs` | L'etichetta "N eventi" a larghezza fissa di 76 px trabocca a sinistra con 10000 o più eventi. | Larghezza fissa più 8 px per ogni cifra oltre la quarta | [V] |
| R7 | bassa | `src/ui/neumorphic.rs` | La LRU di `wide_caps` teneva 4 voci invece di 3. | `>=` come le altre cache, test più stretto | [V] |

### Seconda code review (livello high)

| # | Gravità | File | Problema | Esito | Stato |
| --- | --- | --- | --- | --- | --- |
| S1 | media | `src/ui/table.rs` | Il cursore della scrollbar della tabella stava nello stesso layer di testo e bandiere. tiny-skia disegna quad, poi immagini, poi testo, quindi le righe gli passavano sopra. | Il cursore va in un layer suo, creato solo mentre è visibile (hover o trascinamento): i frame normali non cambiano numero di layer | [V] corretto |
| S2 | media | `build.rs`, `src/ui/mod.rs`, `table.rs` | Su schermi HiDPI (1,25× o 2×) bandiere e chevron erano bitmap da 1× ingrandite con filtro nearest, cioè a scalini. Su `main` il pipeline svg le rasterizzava alla risoluzione fisica. | Ora ci sono anche versioni 2× (44×32 e 14×8). L'app legge il fattore di scala (`window::get_scale_factor` all'apertura e dopo ogni spostamento o resize completato) e usa le versioni 2× quando è > 1 | [V] corretto: harness a `FC_SCALE=2`, bandiere e chevron nitidi. A 1× l'output è bit-identico al commit precedente su 25 stati |
| S3 | media | `src/ui/neumorphic.rs`, `header.rs` | Le ombre usavano il filtro nearest anche su HiDPI, quindi sfumature a blocchi. | Tornate a `Linear`. tiny-skia passa da solo a nearest con trasformazioni di sola traslazione (`pattern.rs:112`), quindi a 1× pixel e costo restano identici; su HiDPI l'ingrandimento torna bilineare come su `main` | [V] corretto. Limite residuo: il bordo di 1 px della card, incorporato nell'anello, su HiDPI è ingrandito in bilineare invece di essere vettoriale, quindi leggermente morbido |
| S4 | media | `src/ui/neumorphic.rs` (anello a 8 pezzi) | Il layer dell'ombra della card sta sopra i widget vicini e la card non ha più la piastra opaca. | Misurato a 1× contro `main` (24 scenari, repaint completo): i widget sopra la card (riga riepilogo, ricerca, CSV/ICS, y<240) sono identici al pixel; lo scarto massimo, 8/255, è sul bordo superiore della card (y≈260–280); sotto la card, con il banner d'errore, 14/255 (P4) | [V] non corretto, differenza cosmetica sotto la soglia percepibile. Riportare la piastra annullerebbe il guadagno di overdraw (commit 2c3b8a3) |
| S5 | bassa (preesistente) | `src/ui/mod.rs` (backdrop del modale) | Con le impostazioni aperte, la rotella sullo sfondo scorreva la tabella sotto e l'header reagiva all'hover, disegnando persino il tooltip sopra il modale. Lo `Stack` di iced 0.13 passa gli eventi a tutti i layer. | Nuovo wrapper `ModalShield`: cattura gli eventi mouse sopra il backdrop | [V] corretto (lo stesso difetto c'era su `main`) |
| S6 | bassa | `src/ui/header.rs` | La parità per la coalescenza del damage usava un `u8` con wrapping e `% 3`: ogni 256 cambi un salto andava perso. | `(p + 1) % 3` come in `table.rs` | [V] |
| S7 | bassa | `src/ui/log_view.rs` | L'hover della scrollbar del log usava la posizione grezza dell'evento invece di `cursor`. | Usa `cursor.position()` | [V] |

### Terza code review (livello high, ultima)

| # | Gravità | File | Problema | Esito | Stato |
| --- | --- | --- | --- | --- | --- |
| T1 | media | `src/ui/table.rs`, `header.rs`, nuovo `text_metrics.rs` | iced_tiny_skia 0.13 ignora il clip passato a `fill_text` (`clip_bounds: _, // TODO`), e l'elisione stimava 6,7 px per carattere: un testo largo (es. maiuscole) poteva uscire dalla colonna e, fuori dal damage della cella, lasciare frammenti vecchi. | Elisione sulla larghezza vera: somma degli advance `hmtx` di Noto Sans (via il `ttf_parser` già riesportato da cosmic-text, nessuna dipendenza nuova), che è esattamente ciò che fa `Shaping::Basic`. Applicata a tutte le celle, alla riga secondaria dell'evento e alle etichette dell'header | [V] corretto. Test: larghezze uguali a cosmic-text entro 0,01 px (maiuscole, accenti, —, €, frecce); il testo eliso sta sempre nella colonna. Sui dati reali in cache 0/2954 celle sbordavano già prima (difetto latente); la stima vecchia però troncava testi che ci stavano ("…Q2 Report 149" ora intero) |
| T2 | media | `src/ui/header.rs` | Premere un'intestazione e rilasciare altrove esegue comunque ordinamento o spostamento. | Falso positivo: su `main` la subscription globale `event::listen_with` (`mod.rs:974`) emette `HeaderDragEnd` a ogni rilascio del tasto sinistro ovunque, quindi il comportamento è identico | [V] non corretto |
| T3 | bassa | `src/ui/neumorphic.rs` | Senza piastra opaca, le ombre dei bottoni CSV/ICS possono sfiorare il bordo della card. | È il caso S4, misurato: al massimo 8/255 sul bordo superiore della card | [V] non corretto, cosmetico |
| T4 | bassa | `src/ui/header.rs` | Con la rotella sopra l'header le colonne scorrono sotto il cursore fermo, ma ombra di hover e tooltip restavano sulla colonna vecchia. | La rotella azzera l'hover fino al prossimo movimento | [V] corretto: scenario harness 27/28, prima 6647 px diversi (tooltip e ombra spostati), ora 0 |
| T5 | bassa | `src/ui/modal_shield.rs`, `mod.rs` | `ModalShield` catturava anche i movimenti del cursore, quindi l'hover sotto il modale restava congelato (es. il bottone Impostazioni restava evidenziato). | Lo shield lascia passare `CursorMoved`/`CursorLeft`; la base è avvolta sempre in `ModalBase`, che a modale aperto le passa il cursore come non disponibile. L'albero dei widget resta stabile | [V] corretto: scenario 25/26, prima 1675 px diversi attorno al bottone, ora 0; nessun hover trapela sotto il backdrop |
| T6 | bassa | `src/ui/log_view.rs` | La rotella nel log scorreva 45 px per riga invece dei 60 dello `Scrollable` di iced usato su `main` (e della tabella). | 60 px | [V] |

### Non corretti (preesistenti o fuori ambito)

| # | Gravità | Problema | Motivo |
| --- | --- | --- | --- |
| P1 | bassa | Hover di un bottone che resta acceso se il cursore entra ed esce senza frame intermedi (stesso bug di `present()` di iced 0.13, senza overlay). Il caso del tooltip è risolto da R2. | Identico su `main`, nasce dallo stato interno dei widget senza messaggi. Si risolve con iced 0.14 (PR #20). |
| P2 | bassa [S] | Le frecce ↑/↓ e ←/→ dell'ordinamento e del tooltip compaiono come glifo mancante nell'harness: Noto Sans incluso non le contiene, e nell'app reale dipende dal fallback dei font di sistema. | Identico su `main`. Da verificare sul desktop. |
| P3 | info | `VirtualTable` e `TableHeader` alterano di 0,001–0,002 px la larghezza dei layer per forzare la coalescenza dei damage. Funziona (verificato a 3 buffer age) ma dipende dall'implementazione interna di iced 0.13. | È il cuore del guadagno su scroll e ordinamento. Da rivedere con iced 0.14. |
| P4 | info | Rispetto a `main`: tooltip dell'header spostato di 1 px, bordo sinistro dell'header premuto diverso di 25/255. Con il banner di errore visibile, l'ombra della card tabella scurisce di ≤ 14/255 la parte alta della prima riga del banner, perché il layer della card viene disegnato sopra il testo successivo. Dopo la chiusura delle impostazioni lo scroll della tabella **resta** dov'era: su `main` veniva azzerato perché l'albero dei widget veniva ricostruito. | Cosmetici. Il terzo è un miglioramento voluto. |
| P5 | info | La PR #20 (iced 0.14) andrà in conflitto con i widget custom, perché l'API `advanced` è cambiata. | Da riallineare in quella PR. |

## Piano di pulizia

1. **CI verde** (sicuro, ~15 min): fmt e clippy. *Eseguito.*
2. **Regressioni visive** (sicuro, ~1 h): ritaglio degli angoli dell'anello, centratura delle bandiere. Verificato con il confronto pixel. *Eseguito.*
3. **Correttezza runtime** (basso rischio, ~1 h): `PresentEpoch`, cache del fuso con impronta, LRU `wide_caps`, fast path numerico. *Eseguito*, con test.
4. **Benchmark di non regressione** (~1 h): harness completo a 31 interazioni contro iter-16. *Eseguito* con **N = 1000 campioni** per interazione, cold start compreso. L'harness è stato portato alla versione aggiornata della skill: `--samples`, checkpoint JSONL con fsync e ripresa, guardia batteria con exit 42. Sono stati corretti anche gli input che a N alto diventavano no-op o eterogenei (scroll verticale, resize, export, shutdown).
   - 2 run per lato, alternate.
   - Mediane entro il rumore tra una run e l'altra.
   - A/B isolati alternati da 4×1000 campioni: scroll verticale 1,710 contro 1,709 ms, hover dell'header +0,8%.
   - RSS di picco 52,7–53,0 MB contro 52,8–53,0, RSS finale 41,0–41,3 contro 41,1.
   - Una regressione vera trovata e corretta. Nell'A/B l'hover dell'header era a +7% contro iter-16; misurando con l'epoca accesa e spenta, circa +2,5% (0,1 ms) veniva dal layer dedicato di `PresentEpoch` e il resto era rumore tra sessioni. Con il quad nel layer radice l'A/B torna a +0,8% (vedi A4).
5. **Code review** (livello high) e correzione di R1–R7. *Eseguito*.
6. **Più invasivo, da fare dopo** (~1–2 giorni): passaggio a iced 0.14 (PR #20), poi eliminazione di `PresentEpoch` e degli hack sub-pixel sui layer, con riscrittura dei widget custom sulla nuova API.

## Ottimizzazioni 120 Hz / RAM (v2.1.1, 13 dicembre 2026)

Passata di ottimizzazione dedicata sul branch `perf/optimize-120hz-ram` (7 iterazioni mantenute, 1 iterazione scartata e revertita) per portare tutte le 25 interazioni rapide sotto il frame budget **120 Hz (`8,334 ms` p99)** senza regressioni RAM o visive, mantenendo il backend CPU `tiny-skia` (scelta preferita rispetto a `wgpu` per preservare ~34 MB di RSS idle e avvio a ~20 ms).

- **Iterazioni mantenute (`iter-01`..`iter-07`)**:
  1. `ModalBackdrop` a 4 strisce disgiunte con inset `1e-3` contro il `<` stretto di `iced_core 0.13` `Rectangle::is_within`.
  2. Baking `1×` della piastra `SURFACE`/`DIVIDER` e bevel `Inset` in `NeuSurface` per bottoni e tab sorgente (`!hidpi`, path vettoriale preservato su HiDPI).
  3. Salvataggio asincrono coalescente di `settings.json` su `spawn_blocking` con sequenza monotona e flush sincrono alla chiusura.
  4. `ComboChevron` inline (`−5` layer), pre-crop verticale ombre `TableHeader` (`−27%` pixel) e clamp dei quad separatori in `VirtualTable`.
  5. `CalendarView::resort` e `CalendarView::reorder_columns` in place con rango cronologico originale per parità esatta di tie-breaking.
  6. Export CSV/ICS e salvataggio cache JSON off-UI-thread su `spawn_blocking` con sequenza monotona anti-race e flush in chiusura (`ui_block_p99_ms`: `4,18–4,92 ms → 1,03–1,22 ms`).
  7. Baking `1×` delle 5 `pick_list` (`neu_combo`) in `NeuSurface` con layer bordo `ACCENT` on-demand solo a menu aperto (`settings-modal-open`: `27 → 8` layer, base `21 → 7`, resize `19 → 5`).
- **Iterazione scartata (`iter-08`)**: inlining dell'anello a 8 pezzi della card nel layer radice con crop dinamico su `crop_bottom`; revertita perché spostava gli indici immagine al toggle del pannello log (`logs-panel-toggle`: `3,56/4,36 ms → 9,28/11,77 ms`, da 3 a 6 damage rect).
- **Risultati apples-to-apples (`N = 1000`, stesso harness a doppio buffer, P-core 6, host scarico 54 °C)**:
  - **25/25 `instant` < 7,0 ms p99** (peggior p99: `9,56 → 6,85 ms`; `settings-modal-open`: `9,56 → 6,76 ms`).
  - RAM: picco RSS `59,3 → 57,9 MB` (`−1,4 MB`), PSS di picco `55,4 → 54,0 MB`, RSS finale `56,2 → 56,1 MB`.
  - Il sospetto leak segnalato su `window-resize-step` (presente identico in `v2.1.0`) è stato verificato come artefatto dell'harness (il loop a 20 cicli cresce monotonicamente da `1200×720` a `1523×929` espandendo gli swapchain pixmap di `HeadlessHost`); su 80 cicli di resize ripristinati a `1370×820`, l'heap live misura `0,0 KB/ciclo`.
- **Audit e parità visiva**: aggiunte guardie a sequenza monotona su `SettingsStore` contro scritture stale in chiusura e clamping del bordo superiore/inferiore in `VirtualTable` per scroll frazionari. Parità visiva contro `v2.1.0` su 29 stati: max diff `4/255` a `1×` (buffer age 1/2/3, zero frame stantii), `1/255` a `2×` HiDPI, `0` pixel di leak su hover modale e rotella header.

## Audit delle modifiche 120 Hz (v2.1.1, 16 dicembre 2026)

Audit del branch `perf/optimize-120hz-ram` rispetto a `main` @ `a3c84e9` (v2.1.0): 15 file, +1649/−202 righe prima delle correzioni. Ho letto riga per riga l'I/O asincrono (impostazioni, cache, export), `resort` e `reorder_columns`, `ModalBackdrop`, `ComboChevron` e le piastre pre-rasterizzate di `NeuSurface`. Poi ho riprodotto ogni difetto con l'harness headless (`.perf-bench`, fuori da git) prima e dopo la correzione.

### Problemi trovati e corretti

| # | Gravità | File | Problema | Prova | Correzione |
| --- | --- | --- | --- | --- | --- |
| C1 | alta | `src/ui/mod.rs` (`SettingsSaved`, `CacheSaved`) | Se la scrittura in background di `settings.json` o `calendar_*.json` falliva, la modifica restava in memoria ma non veniva più ritentata: alla chiusura andava persa. | **[V]** modalità `save-retry` (cartelle in sola lettura durante il salvataggio): HEAD `343150a` FAIL/FAIL, dopo la correzione PASS/PASS | le impostazioni restano "sporche" (ritentate alla modifica successiva o in chiusura), la cache resta in `pending_cache_saves` per il flush finale |
| C2 | alta | `src/ui/mod.rs` (`spawn_settings_save`) | Il flag "salvataggio in corso" veniva azzerato da un drop guard appena finiva la scrittura, prima che la UI vedesse `SettingsSaved(Err)`. Una chiusura in quel momento saltava il flush finale. | **[V]** modalità `save-race` (scrittura fallita e completata, messaggio non ancora consegnato, poi Quit): FAIL prima, PASS dopo | il flag è un `bool` azzerato solo nel gestore di `SettingsSaved` |
| C3 | media | `src/ui/mod.rs` (`ExportPathChosen`) | Con l'export spostato fuori dal thread UI, una chiusura subito dopo la scelta del file poteva perdere l'export (prima era sincrono). | **[V]** lettura del codice: `shutdown_and_exit` non aspettava l'export | `ExportJob` condiviso tra task e chiusura: chi arriva prima scrive il file, una sola volta |
| C4 | media, preesistente | `src/ui/mod.rs` (`selected_row`) | La selezione era un indice: dopo un ordinamento o un filtro risultava evidenziato un altro evento. Il difetto c'era già in v2.1.0. | **[V]** shot `33`/`34`: in v2.1.0 la riga evidenziata dopo l'ordinamento è un altro evento e filtrando la selezione sparisce; ora resta su "Nonfarm Payrolls #43" | la selezione segue l'identità dell'evento; se ci sono duplicati identici sceglie il più vicino al vecchio indice; se l'evento non è più visibile la selezione si toglie |
| C5 | bassa | `src/core/calendar_view.rs` (`resort`) | Con `rows` modificato dall'esterno, lo `zip` con `row_chron_order` perdeva righe in release (solo `debug_assert`). | **[V]** test: fallisce senza la guardia, passa con | se le lunghezze differiscono, l'ordine attuale vale come cronologico |
| C6 | bassa | `src/ui/neumorphic.rs` | A 1× i controlli disabilitati (opacità 0,4) disegnavano la piastra traslucida invece che opaca. | **[V]** lettura; invisibile oggi perché sotto c'è `SURFACE` | i controlli disabilitati usano il percorso vettoriale, identico a v2.1.0 |
| C7 | bassa | `src/ui/mod.rs` (`hidpi`) | Fino al primo `ScaleFactorChanged`, su schermi 2× i primi frame usavano le piastre 1× ingrandite. | **[V]** lettura | `hidpi` parte da `true` (vettoriale, corretto a ogni scala); a 1× il primo messaggio passa alle piastre pre-rasterizzate |
| C8 | bassa | `src/ui/modal_shield.rs` | L'anello `ACCENT` del combo aperto apriva un layer non intersecato con il viewport. | **[V]** lettura | intersezione con il viewport, come `NeuSurface` |
| C9 | bassa | `src/ui/mod.rs` | Gli errori del flush in chiusura venivano ignorati (`let _ =`). | **[V]** lettura | messaggio su stderr: il log in memoria muore con il processo |

### Segnalazioni scartate (con motivo)

- **Ombra del vicino sulla piastra a 1×** (code review): con le piastre nello stesso layer, l'ombra del controllo successivo cade sul bordo destro del precedente. Misurato sugli shot: al massimo **4/255 su una colonna di 1–2 px**, stessa entità delle differenze di anti-aliasing sugli angoli. Correggerlo richiede un layer per controllo o un disegno in due passate, cioè annullare la riduzione dei layer (21 → 7) che dà il guadagno a 120 Hz.
- **Contenuto non ritagliato nel percorso pre-rasterizzato**: tutti i contenuti sono limitati. I combo hanno opzioni fisse (`REGIONS`, `ALL/HIGH/MID/LOW`, `QuickRange`, minuti) a 126/156 px; i pulsanti sono `Shrink`; le etichette dei tab vanno a capo in un contenitore `Fill`, che anche alla finestra minima (820 px) offre almeno 226 px.
- **`save()` e `update_and_save()` senza sequenza**: li usano solo i test di parità (`tests/parity_tests.rs`), l'app usa `update_in_memory` più `save_sequenced`.
- **Countdown fermi fino a 30 s dopo un ordinamento**: è lo stesso ritardo che hanno sempre tra un `ClockTick` e l'altro.
- **`picklist-open-close` +13,9% e `row-select-adjacent` +16% di mediana** (run singoli precedenti): l'A/B interlacciato li smentisce (vedi sotto).
- **RAM "+4 MB"** in un primo A/B: è un artefatto delle transparent huge pages (`always` su questo host), che spostano l'RSS a blocchi di 2 MB a seconda dell'allineamento dell'heap. Ricompilati insieme, i due binari misurano 34,2 contro 34,4 MB, con heap vivo a riposo 12,71 contro 12,78 MB (+72 KB).

### Aperto (preesistente, fuori ambito)

- **[V] frammento vecchio nell'header dopo un cambio di ordinamento** (harness, frame incrementale con buffer age 1 e 3): passando l'ordinamento da "Paese ↑" a "Evento", resta a schermo un pezzo della vecchia "P" ("FPaese") finché l'header non viene ridisegnato. Uguale in v2.1.0 (stessi 84 px, stesso riquadro) e assente nel ridisegno completo. Sembra lo stesso limite del damage di iced 0.13 già segnalato sopra; da riprendere con il passaggio a iced 0.14.

### Parità visiva

**[V]** 35 stati (aggiunti: export disabilitato, pick_list aperto con e senza hover, selezione prima e dopo un ordinamento e dopo un filtro) confrontati con v2.1.0 a buffer age 1, 2 e 3: al massimo 4/255 a 1× e 1/255 a 2×, tranne gli stati `33`/`34`, che cambiano apposta per la correzione C4, e i timestamp del pannello log.

### Prestazioni dopo le correzioni

A/B interlacciato `A1 B1 B2 A2`, `N = 1000` campioni per interazione, P-core 6, v2.1.0 contro questo branch, export escluso dal lato A (lì è sincrono e aspetta il toast).
Questi numeri sostituiscono quelli della sezione precedente, misurati con una versione diversa dell'harness.
Risultato finale (`0f9fae3` + quad opaco, run `audit4`/`audit5`: tre run v2.1.0 contro due del branch, mediana dei p99):

| Interazione | v2.1.0 p99 | v2.1.1 p99 | Variazione |
| --- | ---: | ---: | ---: |
| `settings-modal-open` (la peggiore) | 8,98 ms | 6,44 ms | −28% |
| `settings-commit-tz` | 6,07 ms | 1,77 ms | −71% |
| `source-switch-tab` | 6,03 ms | 4,15 ms | −31% |
| `sort-column-numeric` / `natural` | 5,25 / 5,06 ms | 2,24 / 2,48 ms | −57% / −51% |
| `header-column-move` | 4,19 ms | 1,66 ms | −60% |
| `filter-region-change` / `impact` | 3,66 / 4,08 ms | 2,13 / 2,20 ms | −42% / −46% |
| `logs-panel-toggle` | 4,63 ms | 3,67 ms | −21% |
| `cold-start-first-paint` | 21,79 ms | 18,48 ms | −15% |
| `export-csv` / `ics` (`ui_block_p99`) | sincrono | 1,17–1,27 ms | – |

- **Nessuna regressione** (soglia della skill: oltre +10% **e** oltre +0,5 ms). Tutte le 25 interazioni `instant` restano sotto 7,0 ms p99. Le variazioni più grandi sono `row-select-adjacent` (+0,1–0,2 ms) e `search-typing-keystroke` (+0,05 ms), entrambe sotto soglia. `table-scroll-vertical` ha un outlier occasionale (2,6–2,7 ms) che compare anche su v2.1.0: in tre ripetizioni isolate misura 2,10 / 2,69 / 2,05 ms contro 2,05 ms di v2.1.0.
- **RAM invariata**: RSS a riposo 33,9–34,2 MB contro 34,3–34,5 MB, picco 52,9–53,1 MB contro 53,2 MB, heap vivo a riposo +72 KB.
- **Una regressione introdotta dall'audit, trovata e corretta.** La prima versione di C6 mandava i controlli disabilitati sul percorso vettoriale. Quando i pulsanti di export si disattivavano, quel percorso inseriva un layer e spostava gli indici dei layer successivi: area danneggiata dal 2,4% al 70,9%, raster da 0,8 a 3,2 ms, `ui_block_p99` dell'export da 1,2 a 4,3 ms. Adesso un quad `SURFACE` opaco sotto l'immagine sfumata, nello stesso layer, dà gli stessi pixel (≤ 4/255 contro v2.1.0) senza cambiare la struttura dei layer: `ui_block_p99` di nuovo 1,17–1,27 ms.
- **Harness**: ora consegna sempre `ScaleFactorChanged`, anche a 1×, come fa l'app reale con `get_scale_factor` all'apertura. Senza questo, con C7 (`hidpi` iniziale `true`) l'harness misurava il percorso vettoriale a 1×; il confronto pixel per pixel ha scoperto il problema prima del benchmark.
