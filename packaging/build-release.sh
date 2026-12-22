#!/bin/sh
# Собирает релиз tg-resolver: статический бинарник + .sha256.
#
# Требуется Docker (сборка идёт в rust:alpine, musl → статическая линковка).
# Результат кладётся в dist/ — эти файлы затем публикуются в релиз GitHub
# (имя файла должен совпадать с шаблоном в packaging/install.sh:
#  tg-resolver-linux-<arch> и tg-resolver-linux-<arch>.sha256).
#
set -eu

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
OUT="$ROOT/dist"
VERSION=${TG_RESOLVER_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}

case "$(uname -m)" in
	x86_64) ARCH=x86_64 ;;
	aarch64) ARCH=aarch64 ;;
	*) echo "неподдерживаемая архитектура: $(uname -m)" >&2; exit 1 ;;
esac

mkdir -p "$OUT"

TARGET="${ARCH}-unknown-linux-musl"

echo "==> сборка ($VERSION, linux/$ARCH, target=$TARGET)"
docker run --rm \
	-v "$ROOT:/src" -w /src \
	-e CARGO_HOME=/tmp/cargo \
	rust:1-alpine sh -c \
	"apk add --no-cache musl-dev gcc && rustup target add $TARGET && cargo build --release --target $TARGET"

cp "$ROOT/target/$TARGET/release/tg-resolver" "$OUT/tg-resolver-linux-$ARCH"

if command -v sha256sum >/dev/null 2>&1; then
	(cd "$OUT" && sha256sum "tg-resolver-linux-$ARCH" > "tg-resolver-linux-$ARCH.sha256")
else
	(cd "$OUT" && shasum -a 256 "tg-resolver-linux-$ARCH" > "tg-resolver-linux-$ARCH.sha256")
fi

echo "==> готово:"
ls -lh "$OUT"
