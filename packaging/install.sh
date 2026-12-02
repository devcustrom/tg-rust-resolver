#!/bin/sh
# Установка tg-resolver на хост: скачивает бинарник релиза, проверяет
# контрольную сумму, ставит systemd-юниты, делает первый прогон.
#
# Запуск (из клона репозитория):
#   TG_RESOLVER_VERSION=v0.1.0 sh packaging/install.sh
#
# Либо вручную: скачать из релизов файл tg-resolver-linux-x86_64,
# положить в /usr/local/bin/tg-resolver, chmod +x, и выполнить
#   sudo /usr/local/bin/tg-resolver install
#
set -eu

VERSION="${TG_RESOLVER_VERSION:-latest}"
BASE="https://github.com/devcustrom/tg-rust-resolver/releases/download"
BIN="/usr/local/bin/tg-resolver"

if [ "$(id -u)" != "0" ]; then
	echo "нужны права root" >&2
	exit 1
fi

case "$(uname -m)" in
	x86_64) ARCH="x86_64" ;;
	aarch64) ARCH="aarch64" ;;
	*) echo "неподдерживаемая архитектура: $(uname -m)" >&2; exit 1 ;;
esac

ASSET="tg-resolver-linux-$ARCH"
URL="$BASE/$VERSION/$ASSET"

TMP_BIN="$(mktemp)"
TMP_SUM="$(mktemp)"
trap 'rm -f "$TMP_BIN" "$TMP_SUM"' EXIT

echo "==> загрузка $URL"
if command -v curl >/dev/null 2>&1; then
	curl -fsSL "$URL" -o "$TMP_BIN"
	curl -fsSL "$BASE/$VERSION/$ASSET.sha256" -o "$TMP_SUM" || true
else
	wget -qO "$TMP_BIN" "$URL"
	wget -qO "$TMP_SUM" "$BASE/$VERSION/$ASSET.sha256" || true
fi

if [ -s "$TMP_SUM" ]; then
	echo "==> проверка контрольной суммы"
	expected="$(cut -d' ' -f1 < "$TMP_SUM")"
	actual="$(sha256sum "$TMP_BIN" | cut -d' ' -f1)"
	if [ "$expected" != "$actual" ]; then
		echo "контрольная сумма не совпала" >&2
		exit 1
	fi
else
	echo "==> контрольная сумма недоступна, пропускаем проверку"
fi

install -m 0755 "$TMP_BIN" "$BIN"

echo "==> установка systemd-юнитов"
"$BIN" install

echo
echo "Готово. Проверка: getent hosts api.telegram.org"
