#!/bin/bash
# Create a stable self-signed code-signing identity in the login keychain so
# macOS privacy grants (Full Disk Access / App Data) survive local rebuilds.
set -euo pipefail

if [ "$(uname -s)" != Darwin ]; then
	echo 'This setup script requires macOS.' >&2
	exit 1
fi
for tool in openssl security; do
	command -v "$tool" >/dev/null || {
		echo "Missing dependency: $tool" >&2
		exit 1
	}
done

identity_name="${FINICKY_SIGN_IDENTITY:-Finicky Local Signing}"
case "$identity_name" in
	'' | '-' | *'"'* | *'\'* | *'$'* | *$'\n'*)
		echo "Invalid signing identity name: $identity_name" >&2
		exit 1
		;;
esac
if [[ "$identity_name" =~ ^[0-9A-Fa-f]{40}$ ]]; then
	echo "FINICKY_SIGN_IDENTITY must be a certificate name (CN), not a 40-hex SHA-1 hash: $identity_name" >&2
	exit 1
fi

login_keychain=$(security default-keychain -d user | tr -d ' "')
if [ -z "$login_keychain" ] || [ ! -f "$login_keychain" ]; then
	echo "Could not locate user login keychain: $login_keychain" >&2
	exit 1
fi

find_identity_hash() {
	security find-identity -p codesigning "$login_keychain" 2>/dev/null \
		| awk -v name="\"$identity_name\"" '
			$2 ~ /^[0-9A-F]{40}$/ && index($0, name) > 0 {
				q = index($0, "\"")
				if (q > 0 && substr($0, q, length(name)) == name) {
					print $2
					exit
				}
			}
		'
}

existing_hash=$(find_identity_hash || true)
if [ -n "$existing_hash" ]; then
	echo "Signing identity already exists: \"$identity_name\" ($existing_hash) in $login_keychain"
	exit 0
fi

tmp_dir=$(mktemp -d)
chmod 700 "$tmp_dir"
trap 'rm -rf "$tmp_dir"' EXIT

cat > "$tmp_dir/openssl.cnf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no

[dn]
CN = $identity_name

[ext]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF

openssl req -x509 -newkey rsa:2048 -nodes \
	-keyout "$tmp_dir/key.pem" \
	-out "$tmp_dir/cert.pem" \
	-days 3650 \
	-config "$tmp_dir/openssl.cnf" 2>/dev/null

passphrase=$(openssl rand -hex 24)
openssl pkcs12 -export \
	-name "$identity_name" \
	-inkey "$tmp_dir/key.pem" \
	-in "$tmp_dir/cert.pem" \
	-out "$tmp_dir/identity.p12" \
	-passout "pass:$passphrase" 2>/dev/null

security import "$tmp_dir/identity.p12" \
	-k "$login_keychain" \
	-P "$passphrase" \
	-T /usr/bin/codesign >/dev/null

new_hash=$(find_identity_hash || true)
if [ -z "$new_hash" ]; then
	echo "Imported certificate, but could not find \"$identity_name\" in $login_keychain" >&2
	exit 1
fi

echo "Created signing identity: \"$identity_name\" ($new_hash) in $login_keychain"
echo 'scripts/build-local.sh will automatically sign local builds with this identity.'
