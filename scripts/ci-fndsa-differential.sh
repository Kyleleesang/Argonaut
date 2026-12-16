#!/usr/bin/env bash
# W-6: differential check of fn-dsa's AVX2 vs portable code paths.
#
# fn-dsa picks AVX2 vs portable by runtime CPU detection, so two machines can
# take different paths. Both must produce byte-identical keys/signatures and
# accept the same signatures. signer-core's golden-vector test pins the exact
# bytes (keygen + sign), primitives/falcon verifies; we run both with the
# default (AVX2 if the CPU has it) and with `no_avx2` (portable forced), and
# both runs must pass against the same pinned vectors.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "== default path (AVX2 when available) =="
cargo test -p argonaut-signer-core -p argonaut-primitives-falcon

echo "== portable path (no_avx2) =="
cargo test -p argonaut-signer-core -p argonaut-primitives-falcon \
  --features argonaut-signer-core/no_avx2,argonaut-primitives-falcon/no_avx2
