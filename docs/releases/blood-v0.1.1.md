Blood 0.1.1 rättar ett fel som kunde göra fönstret extremt brett och svart när Claude Code startade. Texten som skickas till skärmläsare fick GTK att begära ett bredare fönster varje gång Claude Code ritade om en hel rad. Nu bestämmer fönstrets storlek hur många tecken som får plats.

## Hämta för Linux

| Dator | Debianpaket |
| --- | --- |
| x86-64, vanliga Intel- och AMD-datorer | [ai-terminal-blood_0.1.1_amd64.deb](https://raw.githubusercontent.com/felixarvid2/terminal/8d6406a34b5a8082857a10014ceff01fed16f1ce/0.1.1/ai-terminal-blood_0.1.1_amd64.deb) |
| 64-bitars ARM | [ai-terminal-blood_0.1.1_arm64.deb](https://raw.githubusercontent.com/felixarvid2/terminal/8d6406a34b5a8082857a10014ceff01fed16f1ce/0.1.1/ai-terminal-blood_0.1.1_arm64.deb) |

[SHA256SUMS](https://raw.githubusercontent.com/felixarvid2/terminal/8d6406a34b5a8082857a10014ceff01fed16f1ce/0.1.1/SHA256SUMS) · [Alla paketfiler](https://github.com/felixarvid2/terminal/tree/8d6406a34b5a8082857a10014ceff01fed16f1ce/0.1.1)

Länkarna går till en fast version i samma GitHub-repo. Under **Assets** finns källkoden. Paketen är byggda för Debian 13 och använder bibliotek som också finns i Ubuntu 24.04.

## Installera

Spara ditt arbete. Kör sedan följande kommando i katalogen där du sparade paketet. Om Blood 0.1.0 har fått svart skärm kan du använda en annan terminal för uppdateringen.

```sh
sudo apt install "./ai-terminal-blood_0.1.1_$(dpkg --print-architecture).deb"
```

Starta om AI Terminal · Blood efter installationen och kör `claude` igen. Den vanliga AI Terminal påverkas inte.

För att kontrollera hämtningen kan du även spara `SHA256SUMS` i samma katalog och köra `sha256sum --check --ignore-missing SHA256SUMS` före installationen.

## Verifiering

På amd64 återskapade vi felet i 0.1.0 med Claude Code 2.1.358. I 0.1.1 kunde vi starta Claude Code, skriva i prompten, ändra fönsterstorlek och återgå till Bash. Testet kördes i en tillfällig hemkatalog utan anrop till modellen.

Ett nytt automatiserat test kontrollerar att rader som fyller hela bredden lämnar fönsterstorleken oförändrad och att tangentbordet fungerar efter en manuell storleksändring. Testet gick igenom med både Cairo och OpenGL. Vi kontrollerade även text och markörposition via AT-SPI. ARM64-paketet provades med QEMU.
