# Financial Calendar

Calendari economici **ForexFactory/Faireconomy** e **FXStreet** in un'applicazione desktop **Rust nativa** (`iced` + `tiny-skia`) con design system **Dark Neumorphism**. Versione **2.1.0**.

## Installazione e avvio

Richiede Linux desktop (CachyOS/Arch + KDE Plasma Wayland prima classe) e toolchain Rust (`rustup`).

```bash
chmod +x install.sh
./install.sh
~/.local/bin/financial-calendar
```

L'installer compila il binario singolo ottimizzato in `--release` (~18 MiB con font `Noto Sans` e 38 bandiere pre-rasterizzate in fase di build, a 1× e 2×), lo installa in `~/Programmi/financial_calendar/financial-calendar` e aggiorna `~/.local/bin/financial-calendar`. `--debug` abilita il salvataggio JSON di debug e logging dettagliato.

## Funzioni

- Sorgenti separate e vista **Tutti**, con indicazione dei probabili duplicati (`D1`, `D2`, …) senza eliminare eventi.
- Copertura diversa per sorgente: ForexFactory pubblica la **settimana corrente** (domenica–sabato), FXStreet i **prossimi 7 giorni UTC**.
- Filtri per paese, impatto e data; ricerca istantanea (debounce 250 ms); Oggi, Domani, Prossime 24 h e Data specifica. Fusi `local` (`$TZ` / `/etc/localtime`), `UTC`, IANA (`Europe/Rome`) e offset (`UTC+02:00`) con gestione DST per-evento.
- Ordinamento cliccando le intestazioni (valori economici come `-0.5%`, `9.5K`, `-$1.2B`, `25bps` ordinati per grandezza numerica; vuoti sempre in fondo); riordino colonne tramite trascinamento o **Alt+← / Alt+→**. Preferenze salvate per sorgente.
- Refresh asincrono `reqwest` con scadenza globale 35 s, cap streaming 8 MiB, retry bounded e cancellazione immediata; cache persistente atomica e compatibilità con i dati/migrazioni `ig` precedenti.
- Auto-refresh a 5/15/30/60 min (`0` disattiva). **Ctrl+R** aggiorna ForexFactory, **Ctrl+F** FXStreet, **Ctrl+Q** chiude in modo ordinato.
- Countdown, prossimo evento HIGH evidenziato e notifiche Freedesktop D-Bus native via `zbus` (consegna confermata `u32`, deduplica cross-source).
- Export atomico CSV (con protezione formule che preserva i numeri economici) e ICS RFC 5545 (folding a 75 byte UTF-8, UID compatibili legacy) tramite XDG Desktop Portal.
- Log consultabile e copiabile (ring buffer 250 righe), persistenza geometria con debounce 250 ms, gestione pulita `SIGTERM`/`SIGINT` con terminazione forzata al secondo segnale.

## Architettura

| Cartella / Crate | Responsabilità |
| --- | --- |
| `src/core/` | Dominio puro indipendente dalla UI: modelli, fusi/DST, impostazioni, cache, query, ordinamento, matching duplicati, export CSV/ICS, policy notifiche |
| `src/net/` | Client HTTP asincrono bounded (`reqwest`) e scraper ForexFactory / FXStreet |
| `src/ui/` | Interfaccia Dark Neumorphism (`iced` + `tiny-skia`), scorciatoie, geometria finestra e ciclo di vita |
| [`rust-suite-common`](https://github.com/Cartaz/rust-suite-common) | Crate condivise della suite (`suite-platform`, `suite-dbus`, `suite-ui`) |
| `assets/` | Bandiere SVG, icona e font `Noto Sans` (embedded nel binario) |
| `tests/` | Test di parità, regressioni e fixture anonimizzate dei feed |
