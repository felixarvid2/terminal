# AI Terminal · Blood

En Linuxterminal för Wayland och X11, skriven i [Blood](https://blood-lang.org/). Öppna flikar, dela en ruta och fortsätt med samma skal när du öppnar fönstret igen. En valfri agent kan förklara ett fel direkt i sidopanelen.

![AI Terminal med ett misslyckat kommando och agentens svar på svenska](docs/terminal.png)

*Skärmbilden visar den körande Blood-versionen med ett förberett svar från [testagenten](tests/fake_goose.py).*

## Installera

Hämta paketet för din dator från [Blood 0.1.1](https://github.com/felixarvid2/terminal/releases/tag/blood-v0.1.1). I Debian 13 och Ubuntu 24.04 använder en vanlig x86-64-dator `amd64` och en 64-bitars ARM-dator `arm64`. Öppna en terminal i katalogen där du sparade filen och kör

```sh
sudo apt install "./ai-terminal-blood_0.1.1_$(dpkg --print-architecture).deb"
ai-terminal-blood
```

Det här är en separat förhandsversion. Den kan vara installerad samtidigt som [originalet i Rust](https://github.com/felixarvid2/terminal/tree/main). Den har egen ikon, egen konfiguration och egna sessioner. Du hittar den i programmenyn som **AI Terminal · Blood**. Uppdateringar för Blood publiceras som egna GitHub-releaser.

## Kom igång

| Tangenter | Funktion |
| --- | --- |
| Ctrl+Shift+P | Sök bland alla kommandon, även med deras engelska namn |
| Ctrl+Shift+T / N | Öppna en flik eller ett fönster |
| Ctrl+Shift+D / Ctrl+Shift+Alt+D | Dela åt höger eller nedåt |
| Ctrl+Shift+pil | Gå till nästa ruta i den riktningen |
| Ctrl+Shift+Alt+pil | Flytta gränsen mellan rutor |
| Ctrl+Shift+Z | Förstora en ruta eller visa alla igen |
| Ctrl+PgUp / PgDn, Alt+1 … 9 | Byt flik |
| Ctrl+Shift+Alt+T | Öppna den senast stängda fliken med samma namn, skalrutor och kataloger |
| Ctrl+Shift+O | Visa fliköversikten |
| Ctrl+Shift+W / Q | Stäng rutan eller hela fönstret |
| Ctrl+Shift+C / V | Kopiera eller klistra in |
| Ctrl+Shift+Alt+C | Kopiera det senaste kommandots utskrift |
| Ctrl+Shift+F | Sök i historiken med text eller reguljära uttryck |
| Ctrl+Shift+X | Markera med tangentbordet. Tryck v, flytta och tryck Enter |
| Ctrl+Shift+Mellanslag | Välj en länk eller en sökväg med tangenterna |
| Alt+PgUp / PgDn | Gå till föregående eller nästa kommando |
| Ctrl+Shift+H | Visa historiken i `$PAGER` |
| Ctrl+Shift+A / E | Öppna agentpanelen eller be om en förklaring |
| Ctrl+komma | Öppna inställningarna |
| F11 | Växla helskärm |

I markeringsläget går du ordvis med **w**, **b** och **e**. Med Skift räknas en hel sökväg som ett ord. **V** väljer rader och **Ctrl+V** väljer block. **o** byter ände på markeringen och **%** går till motsvarande parentes. **Esc** tar bort markeringen. Tryck igen för att lämna läget.

Skärmläsare kan läsa den synliga terminaltexten och följa markören via AT-SPI. Med Ctrl+Shift+B går du till knapparna. Tab går vidare och Esc går tillbaka till terminalen.

`ai-terminal-blood --keys` visar alla kommandon och dina kortkommandon. Du kan ändra dem i `~/.config/ai-terminal-blood/config.toml`. Se [exempelfilen](config.toml) och [färger och teman](docs/themes.md).

Bash, zsh och fish kan markera var ett kommando börjar och slutar. Terminalen laddar [skalintegrationen](shell/) när den startar skalet. Dina startfiler lämnas i fred. Med `ssh_integration = true` under `[terminal]` kan du också få markeringar i ett interaktivt SSH-skal. `command ssh` går direkt till SSH-klienten.

### Grafik

Processorn ritar som standard med Cairo. Du kan byta till **OpenGL** under **Ritning** i inställningarna eller sätta `api = "gl"` under `[gpu]`. Ändringen gäller direkt. Båda lägena uppdaterar de rader som ändrats. OpenGL-läget sparar även färdiga textrader och textfragment i grafikminnet. Om OpenGL 3.2 saknas används CPU-läget. Skriv `AIT_RENDER_INFO=1 ai-terminal-blood` i ett annat fönster för att se vilket läge som används.

## Agenten

Du kan använda terminalen utan en agent. För den som kör `goose serve` med ACP är standardadressen `ws://127.0.0.1:3284/acp`. Terminalen läser `[goose]` och `[privacy]` från `/etc/ai/agent.toml` och nyckeln från `/etc/ai/client/goose-secret`. Variablerna `AI_AGENT_CONFIG` och `AI_ACP_SECRET` kan ersätta de värdena. Anslutningen är begränsad till den lokala datorn. Vilken modelltjänst agenten i sin tur använder beror på hur du har ställt in Goose.

1. Kör ett kommando som misslyckas och tryck **Ctrl+Shift+E**. Har du markerat text får den företräde. Finns varken markering eller ett fel används den synliga skärmen.
2. För en egen fråga öppnar du panelen med **Ctrl+Shift+A**. Välj vilka tidigare kommandon som ska följa med. **Ctrl+Enter** visar frågan och det bifogade materialet innan du skickar.
3. **Infoga** lägger en föreslagen kommandorad vid prompten. Läs den och tryck själv Enter om du vill köra den. Verktygsförfrågningar från agenten visas separat och kan nekas.

Inget skickas till agenten förrän du ber om det. Filtret maskerar vanliga lösenord och nycklar och kan utökas med `redact_keys` och `redact_patterns`. Det kan missa hemligheter. Sätt `review = true` under `[agent]` för att alltid granska först. Prova anslutningen från kommandoraden med `ai-terminal-blood --check "Vad är en inod?"`.

## Flikar och processer

- **Fortsätt där du var.** Välj `leave-window` i Ctrl+Shift+P för att lämna programmen igång. Öppna terminalen igen eller använd `--list` och `--resume NUMMER`. `--end NUMMER` avslutar den frikopplade gruppen. Detta kräver en privat `$XDG_RUNTIME_DIR`. Varje hjälpprocess behåller upp till 8 MiB PTY-data i minnet för återanslutningen. Efter mycket utskrift kan början saknas.
- **Återskapa layouten.** Med `restore_tabs = true` under `[window]` sparas flikar, namn, kataloger och delningar i `~/.local/state/ai-terminal-blood/tabs.toml`. En layout innehåller varken utskrifter eller körbara kommandon. En frikopplad session har företräde vid start utan argument.
- **Spara en uppsättning.** Sök efter `save-set` i paletten. En namngiven uppsättning i `~/.config/ai-terminal-blood/sets/` kan även innehålla kommandon. **De körs när du öppnar uppsättningen.** Läs därför igenom en fil du har fått från någon annan innan du använder den.

Exempel på `sets/projekt.toml` som du öppnar med `ai-terminal-blood --set projekt`

```toml
[[tab]]
name = "Projekt"
beside = [{ cwd = "~", command = "pwd" }, { cwd = "/tmp" }]
part = 0.6

[[tab]]
name = "Skal"
cwd = "~"
```

### Om fönstret kraschar

Vid en allvarlig felsignal sparar programmet en lokal rapport i `~/.local/state/ai-terminal-blood/crash/last-crash.txt`. Nästa fönster visar var filen ligger. Den innehåller bara programnamn, version, processnummer, grafikbibliotek och signal. Endast den senaste rapporten sparas. Den skickas aldrig iväg.

## Bygga från källkod

Använd [Blood 0.0.27](https://github.com/anomalyco/blood/releases/tag/v0.0.27). I Debian 13 behövs följande byggverktyg och bibliotek.

```sh
sudo apt install git make clang pkg-config libgtk-3-dev libfontconfig1-dev libepoxy-dev libsoup-3.0-dev dpkg-dev
git clone --branch blood https://github.com/felixarvid2/terminal.git terminal-blood
cd terminal-blood
make test
make
build/ai-terminal-blood
```

`make dev` bygger för utveckling. `make deb` skapar ett paket i `build/deb/`. Beroendena hämtas och verifieras med [package.lock](package.lock) före det lokala bygget. Om Clang ligger utanför systemets kataloger kan Blood behöva hitta kompilatorns egna huvudfiler. Placera i så fall en kopia av [byggskriptet](packaging/clang-gtk) bredvid din Clang i verktygskedjans `bin/` och sätt `BLOOD_CC` till skriptets fullständiga sökväg. Variabeln `CLANG` väljer vilken Clang skriptet anropar.

### Vad som är skrivet i Blood

[Programmet](src/) hanterar terminalemulering med Bloods `vt`, skalen via `pty`, inmatning, layout, bildvisning, inställningar, sökning, agentprotokoll och sekretessregler. [C-koden](native/) kopplar det till GTK 3, Cairo, OpenGL, Pango, libsoup och Linux. Drivrutinen väljer grafikkort. Rust-versionens Vulkan-läge och val av ett specifikt kort ingår inte. Sixel och Kitty kan visa bilder som överförs i terminalströmmen. Terminalen läser inga bildfiler på uppmaning av ett program i skalet.

### Testa

`make test` kör Blood-testerna. [Testerna med fönster](tests/window.py) använder Xvfb, en egen hemkatalog och en lokal testagent. [Wayland-testet](tests/wayland.py) kör GTK direkt mot Weston med Xvfb som virtuell skärm och inmatning.

```sh
sudo apt install python3 python3-websockets xvfb xauth xdotool xclip imagemagick weston libgl1-mesa-dri dbus-daemon fish zsh \
    python3-gi gir1.2-gtk-3.0 gir1.2-atspi-2.0 at-spi2-core
make integration
make wayland
make accessibility
```

Kör `python3 tests/package.py build/deb/*.deb` efter `make deb` för att verifiera paketinnehållet och köra det installerade programmet från en tillfällig katalog. För ett ARM64-paket på x86-64 kan du ange sökvägen till ett ARM64-system med `QEMU_LD_PREFIX` och använda `qemu-aarch64`. [Återanslutningstestet](tests/reattach.py) startar hjälpprocessen och fönstret var för sig och kontrollerar att de använder samma skal.

## Licens

[MIT](LICENSE). Licenser för de medföljande typsnitten finns i [assets/fonts](assets/fonts/). Licenser för Blood och dess beroenden finns i [packaging/licenses](packaging/licenses/).
