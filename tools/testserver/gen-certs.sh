#!/bin/sh
# Generates a throwaway CA, a localhost server cert and a client identity (client.p12, password
# "ermine") into the directory given as $1 (default: ./certs). Used by server.py for the TLS /
# client-certificate checks.
set -e
out=${1:-certs}; mkdir -p "$out"; cd "$out"
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 30 -subj "/CN=Ermine Test CA/O=ermine" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -keyout server.key -out server.csr -subj "/CN=localhost" 2>/dev/null
printf "subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\n" > server.ext
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out server.pem -days 30 -extfile server.ext 2>/dev/null
openssl req -newkey rsa:2048 -nodes -keyout client.key -out client.csr -subj "/CN=ermine-test-user/O=ermine" 2>/dev/null
printf "extendedKeyUsage=clientAuth\n" > client.ext
openssl x509 -req -in client.csr -CA ca.pem -CAkey ca.key -CAcreateserial -out client.pem -days 30 -extfile client.ext 2>/dev/null
openssl pkcs12 -export -out client.p12 -inkey client.key -in client.pem -certfile ca.pem -passout pass:ermine -legacy 2>/dev/null \
  || openssl pkcs12 -export -out client.p12 -inkey client.key -in client.pem -certfile ca.pem -passout pass:ermine
echo "certs written to $(pwd)"
