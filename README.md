# AI Terminal · Blood

Här finns de verifierade Debianpaketen för [Blood-versionen av AI Terminal](https://github.com/felixarvid2/terminal/tree/blood). Varje katalog hör till en separat förhandsversion. Hämta filen för din arkitektur via länkarna i [releasen](https://github.com/felixarvid2/terminal/releases/tag/blood-v0.1.0).

## 0.1.0

- [amd64 och arm64 med SHA256SUMS](0.1.0/)
- [Källkod för bygget](https://github.com/felixarvid2/terminal/tree/c37d261d93bd4365b8cc4ad56be005b9666cc741)
- [Licenser](https://github.com/felixarvid2/terminal/tree/c37d261d93bd4365b8cc4ad56be005b9666cc741/packaging/licenses)

För att kontrollera en fil sparar du även `SHA256SUMS` i samma katalog och kör

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

På Debian 13 med Blood 0.0.27 byggdes det inbyggda amd64-paketet om från den angivna källkoden med `make deb`. Kontrollsumman var densamma vid båda byggena. ARM64-paketet korskompilerades för Linux med Clang och provades med QEMU.
