// Writes the certificates of the TLS tests: go run main.go ../tls
package main

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/pem"
	"math/big"
	"net"
	"os"
	"path/filepath"
	"time"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func main() {
	write := func(name, kind string, der []byte) {
		data := pem.EncodeToMemory(&pem.Block{Type: kind, Bytes: der})
		check(os.WriteFile(filepath.Join(os.Args[1], name), data, 0o644))
	}

	var ca *x509.Certificate
	var caKey *ecdsa.PrivateKey
	for i, name := range []string{"ca", "server", "client"} {
		key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		check(err)
		cert := &x509.Certificate{
			SerialNumber:          big.NewInt(int64(i + 1)),
			Subject:               pkix.Name{CommonName: "imgproxy test " + name},
			NotBefore:             time.Date(2020, 1, 1, 0, 0, 0, 0, time.UTC),
			NotAfter:              time.Date(2120, 1, 1, 0, 0, 0, 0, time.UTC),
			BasicConstraintsValid: true,
			IsCA:                  name == "ca",
			KeyUsage:              x509.KeyUsageDigitalSignature,
		}
		if cert.IsCA {
			cert.KeyUsage |= x509.KeyUsageCertSign
			ca, caKey = cert, key
		} else {
			cert.ExtKeyUsage = []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth, x509.ExtKeyUsageClientAuth}
			cert.IPAddresses = []net.IP{net.IPv4(127, 0, 0, 1)}
			cert.DNSNames = []string{"localhost"}
		}
		der, err := x509.CreateCertificate(rand.Reader, cert, ca, &key.PublicKey, caKey)
		check(err)
		write(name+".pem", "CERTIFICATE", der)
		if !cert.IsCA {
			der, err = x509.MarshalPKCS8PrivateKey(key)
			check(err)
			write(name+".key", "PRIVATE KEY", der)
		}
	}
}
