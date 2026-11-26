#!/usr/bin/env bash
# The S3 conformance test of the Belegablage (crates/decuma-belege/tests/ablage.rs) against a throwaway
# RustFS (S3-compatible, Apache-2.0; MinIO publishes no images) in docker on a free local port, with
# throwaway credentials. Run by the gate (scripts/gate.sh); the container is removed on exit.
set -euo pipefail
cd "$(dirname "$0")/.."
name=decuma-s3-$$
export AWS_ACCESS_KEY_ID=decuma AWS_SECRET_ACCESS_KEY=decuma-test-secret AWS_REGION=us-east-1 AWS_ALLOW_HTTP=true \
  DECUMA_TEST_S3=s3://decuma-test
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT
docker run -d --rm --name "$name" -p 127.0.0.1::9000 -e RUSTFS_ACCESS_KEY="$AWS_ACCESS_KEY_ID" \
  -e RUSTFS_SECRET_KEY="$AWS_SECRET_ACCESS_KEY" rustfs/rustfs:1.0.6 >/dev/null
export AWS_ENDPOINT_URL=http://$(docker port "$name" 9000/tcp | head -1)
for i in $(seq 30); do
  curl -sf -o /dev/null --aws-sigv4 "aws:amz:$AWS_REGION:s3" --user "$AWS_ACCESS_KEY_ID:$AWS_SECRET_ACCESS_KEY" \
    -X PUT "$AWS_ENDPOINT_URL/decuma-test" && break
  [ "$i" = 30 ] && { docker logs "$name"; exit 1; }
  sleep 1
done
cargo test -q -p decuma-belege --test ablage s3_backend_passes_conformance
