#!/usr/bin/env bash
# Local installer for Financial Calendar (Rust native v2.0.0).

set -Eeuo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${SCRIPT_DIR}"

export PATH="${HOME}/.cargo/bin:${PATH}"

if ! command -v cargo >/dev/null 2>&1; then
    echo "ERRORE: cargo/rustc non trovato. Installa Rust con rustup."
    exit 1
fi

echo "=== Installazione Calendario Finanziario (Rust) ==="
echo "[1/3] Compilazione release ottimizzata..."
cargo build --release --locked

INSTALL_DIR="${INSTALL_DIR:-${HOME}/Programmi/financial_calendar}"
BIN_DIR="${HOME}/.local/bin"
APP_DIR="${HOME}/.local/share/applications"

echo "[2/3] Installazione binario in ${INSTALL_DIR}..."
mkdir -p "${INSTALL_DIR}" "${BIN_DIR}" "${APP_DIR}"
install -m 755 "${SCRIPT_DIR}/target/release/financial-calendar" "${INSTALL_DIR}/financial-calendar"

cat > "${BIN_DIR}/financial-calendar" <<EOF
#!/usr/bin/env bash
exec "${INSTALL_DIR}/financial-calendar" "\$@"
EOF
chmod 755 "${BIN_DIR}/financial-calendar"

echo "[3/3] Verifica smoke..."
"${INSTALL_DIR}/financial-calendar" --bench-core >/dev/null

echo "Installazione completata."
echo "Avvio: ${BIN_DIR}/financial-calendar"
