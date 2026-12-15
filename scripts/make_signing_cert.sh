#!/bin/zsh
# 生成发布用的签名证书，存进本机钥匙串，并上传到 GitHub 仓库的 Secrets 供 CI 使用。只需要运行一次。
# 换证书会让已安装的版本无法在软件里更新，所以已经有证书时不会重新生成。
set -e
REPO="di404/jietu"
NAME="Jietu Release"

if security find-identity -p codesigning | grep -q "\"$NAME\""; then
  echo "钥匙串里已经有“$NAME”证书了。" >&2
  exit 1
fi
if gh secret list -R "$REPO" | grep -q '^MACOS_CERT_P12'; then
  echo "GitHub 上已经有签名证书了，重新生成会让已安装的版本无法更新。" >&2
  exit 1
fi

umask 077
DIR=$(mktemp -d)
trap 'rm -rf "$DIR"' EXIT
cat > "$DIR/cert.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = $NAME
[v3]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF

export P12_PASSWORD=$(/usr/bin/openssl rand -hex 24)
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 7300 \
  -keyout "$DIR/key.pem" -out "$DIR/cert.pem" -config "$DIR/cert.cnf" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$DIR/key.pem" -in "$DIR/cert.pem" \
  -out "$DIR/cert.p12" -passout env:P12_PASSWORD

security import "$DIR/cert.p12" -k "$HOME/Library/Keychains/login.keychain-db" -P "$P12_PASSWORD" -T /usr/bin/codesign
base64 -i "$DIR/cert.p12" | gh secret set MACOS_CERT_P12 -R "$REPO"
printf %s "$P12_PASSWORD" | gh secret set MACOS_CERT_PASSWORD -R "$REPO"
echo "完成。之后推送 v* 标签发布的 macOS 版都会用这个证书签名。"
