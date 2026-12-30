# AI Terminal · Blood

Här finns de verifierade Debianpaketen för [Blood-versionen av AI Terminal](https://github.com/felixarvid2/terminal/tree/blood). Varje katalog hör till en separat förhandsversion. Hämta filen för din arkitektur via länkarna i [releasen](https://github.com/felixarvid2/terminal/releases/tag/blood-v0.1.1).

## 0.1.1

- [amd64 och arm64 med SHA256SUMS](0.1.1/)
- [Källkod för bygget](https://github.com/felixarvid2/terminal/tree/092b8e735ca2fdf404b318b4c63e3919fd45b62a)
- [Licenser](https://github.com/felixarvid2/terminal/tree/092b8e735ca2fdf404b318b4c63e3919fd45b62a/packaging/licenses)

## 0.1.0

- [amd64 och arm64 med SHA256SUMS](0.1.0/)
- [Källkod för bygget](https://github.com/felixarvid2/terminal/tree/c37d261d93bd4365b8cc4ad56be005b9666cc741)
- [Licenser](https://github.com/felixarvid2/terminal/tree/c37d261d93bd4365b8cc4ad56be005b9666cc741/packaging/licenses)

För att kontrollera en fil sparar du även `SHA256SUMS` i samma katalog och kör

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

Paketen byggdes på Debian 13 med Blood 0.0.27. ARM64-paketen korskompilerades för Linux med Clang och provades med QEMU.
