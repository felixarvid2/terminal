# ai-terminal

En snabb terminal i Rust som drar lite minne, för [AI-native LFS](https://github.com/felixarvid2/lfs). Systemets AI-agent förklarar fel och föreslår kommandon direkt i fönstret.

![Terminalen med agentens panel](docs/terminal.png)

*Bilden är tagen mot en låtsasagent med ett färdigt svar (`tests/fake_goose.py`).*

- **Emuleringen** är [alacritty_terminal](https://crates.io/crates/alacritty_terminal), samma motor som i Alacritty. Den ligger i `vendor/` med en ändring: raderna som har rullat ur bild packas och tar en bråkdel av minnet. [Vad som skiljer](vendor/alacritty_terminal/CHANGES.md).
- **Urklipp i Wayland** är [smithay-clipboard](https://crates.io/crates/smithay-clipboard), i `vendor/` med ett tillägg: det tar även emot filer och text som dras till fönstret. [Vad som skiljer](vendor/smithay-clipboard/CHANGES.md).
- **Ritningen** görs av processorn, och bara det som har ändrats ritas om. Då behövs inga grafikdrivrutiner, som annars tar det mesta av minnet, och grafikkortet får sova. Med `api = "gpu"` under `[gpu]` ritar grafikkortet i stället, med [wgpu](https://wgpu.rs).
- **Agenten** är `goose serve` från lfs, över ACP på `127.0.0.1`. Utan den är det en vanlig terminal.

## Agenten

När ett kommando misslyckas visas *Förklara* nere i fönstret. Tryck på den, eller Ctrl+Shift+E, så får agenten kommandot, felkoden och utskriften. Är något markerat gäller frågan det i stället. Ctrl+Shift+A öppnar panelen för egna frågor.

- **Inget skickas förrän du ber om det.** *Visa det som skickades* visar exakt vad agenten fick.
- **Granska först** med Ctrl+Enter eller ögat i panelen: då ser du allt som skulle skickas och kan ändra i det. Med `review = true` under `[agent]` sker det varje gång.
- **Välj vad som följer med.** Pilen ovanför frågan visar de senaste kommandona, och de du kryssar i skickas tillsammans.
- **Lösenord och nycklar stryks först**, med reglerna i `[privacy]` i `/etc/ai/agent.toml` och de inbyggda. Reglerna känner igen vanliga mönster, inte alla hemligheter.
- **Inget kommando körs av sig självt.** *Infoga* lägger förslaget på prompten, och du trycker Enter. Kommandon som till exempel tar bort filer får en varning.
- **Markera i svaren** med musen, så kopieras texten som i terminalen.
- **Samtalet fortsätter** om anslutningen bryts, när `goose serve` kan läsa in det igen. Annars börjar ett nytt, och det står i panelen.
- **Verktyg godkänner du.** Vill agenten göra något själv visas vad, med *Tillåt en gång*, *Tillåt alltid* och *Neka*.

Terminalen behöver veta var ett kommando börjar och slutar. Det ordnar den själv i bash, zsh och fish, utan att ändra dina filer.

Prova förbindelsen utan fönster:

```bash
ai-terminal --check "Vad är en inod?"
```

## Installera

På Ubuntu 24.04, Pop!_OS 24.04, Debian 13, PikaOS 4 och nyare. Terminalen finns för x86_64 och arm64.

Med `apt` kommer nya versioner med systemets övriga uppdateringar. [Förrådet](docs/apt.md) lägger du till en gång:

```bash
sudo apt install curl
sudo curl -fsSo /usr/share/keyrings/ai-terminal.gpg https://felixarvid2.github.io/terminal/ai-terminal.gpg
echo "deb [signed-by=/usr/share/keyrings/ai-terminal.gpg] https://felixarvid2.github.io/terminal stable main" | sudo tee /etc/apt/sources.list.d/ai-terminal.list
sudo apt update && sudo apt install ai-terminal
```

Utan förrådet hämtar du `.deb`-filen från [senaste versionen](https://github.com/felixarvid2/terminal/releases/latest) och installerar den från katalogen där den ligger:

```bash
sudo apt install ./ai-terminal_*.deb
```

Använder du KDE Plasma, som i PikaOS, står det i [handboken](docs/handbook.md#kde-plasma-och-pikaos) hur den blir standardterminal.

## Bygga

Kräver Rust 1.95 eller senare. Inga utvecklingspaket behövs: Wayland, X11, xkbcommon, Vulkan och OpenGL öppnas först när de används.

```bash
cargo build --release --locked
```

```bash
target/release/ai-terminal
```

`packaging/deb.sh` bygger `.deb`-filen i `target/deb/`. Den passar systemet den byggs på och nyare. En ny version släpps av sig själv när en PR som höjer `version` i `Cargo.toml` och lägger till `docs/releases/VERSION.md` mergas.

I LFS byggs den med `lpkg`, se [packaging/lfs](packaging/lfs/README.md).

## Använda

| Kortkommando | Gör |
| --- | --- |
| Ctrl+Shift+P | Alla kommandon, att söka bland |
| Ctrl+Shift+E | Förklara det markerade, senaste felet eller skärmen |
| Ctrl+Shift+A | Agenten |
| Ctrl+Shift+T / N | Ny flik / nytt fönster |
| Ctrl+Shift+D / Ctrl+Shift+Alt+D | Dela: ny ruta till höger / under |
| Ctrl+Shift+pil | Gå mellan rutorna; med Alt flyttas kanten |
| Ctrl+Shift+Z | Visa bara en ruta, eller alla igen |
| Ctrl+Shift+W / Q | Stäng rutan eller fliken / fönstret |
| Ctrl+Shift+Alt+T | Öppna en stängd flik igen |
| Ctrl+PgUp / PgDn, Alt+1 … 9 | Byt flik |
| Ctrl+Shift+O | Översikt över flikarna |
| Ctrl+Shift+C / V | Kopiera / klistra in |
| Ctrl+Shift+Alt+C | Kopiera det senaste kommandots utskrift |
| Ctrl+Shift+F | Sök, även med reguljära uttryck |
| Ctrl+Shift+Mellanslag | Välj en länk, sökväg, hash eller adress med tangenterna |
| Alt+PgUp / PgDn | Föregående / nästa kommando |
| Ctrl+Shift+H | Visa allt i `$PAGER` |
| Ctrl+Shift+K | Rensa skärmen och historiken |
| Shift+PgUp / PgDn | Bläddra |
| Ctrl++ / - / 0 | Textens storlek |
| Ctrl+klick | Öppna en länk |
| Alt+klick / dra | Flytta markören på kommandoraden / markera ett block |
| Shift+mus | Markera när ett program använder musen |
| Ctrl+, | Inställningarna |
| Ctrl+Shift+B | Gå mellan knapparna; Tab går vidare, Enter trycker och Esc går tillbaka |
| F11 | Helskärm |

Alla tangenter kan bytas under `[keys]` i inställningarna. `ai-terminal --keys` visar vad kommandona heter, även de som saknar tangent: döp om fliken, skriv i alla rutor samtidigt och så vidare.

- **Kommandon som misslyckats** har ett rött streck i kanten och märken i rullningslisten. Bläddrar du i en lång utskrift står kommandot kvar överst; tryck på det för att gå dit.
- **Långa kommandon** (över 10 sekunder) säger till när de är klara, om fönstret eller fliken inte syns. Program kan också säga till själva (OSC 9, 99 och 777) och visa hur långt de kommit (OSC 9;4). Det kräver `notify-send`.
- **Det som körs överlever fönstret.** Stänger du ett fönster där något körs kan du låta det fortsätta, och nästa fönster tar fram det igen med utskrifter och bilder. Detsamma gäller om terminalen kraschar eller när du byter till en ny version. [Handboken](docs/handbook.md#när-fönstret-stängs) visar hur.
- **Flikarna från förra gången** kommer tillbaka om du sätter `restore_tabs = true`: flikar, rutor, namn och kataloger. Kommandon och utskrifter sparas inte.
- **Uppsättningar**: spara flikar, rutor och kommandon under ett namn och öppna dem igen, från fönstret eller med `ai-terminal --set NAMN`. [Handboken](docs/handbook.md#spara-en-uppsättning) visar hur filen ser ut.
- **Det du markerar kopieras direkt**, utan Ctrl+Shift+C. Stäng av med `copy_on_select = false`.
- **Markera med tangenterna** (Ctrl+Shift+X): pilarna eller vi:s tangenter flyttar, `v` markerar och Enter kopierar.
- **Bilder** från till exempel `chafa`, `timg`, `kitten icat` och `yazi` visas, med [kittys protokoll](https://sw.kovidgoyal.net/kitty/graphics-protocol/) eller sixel. Rörliga bilder i kittys protokoll spelas upp så länge de syns. Program får inte be terminalen att öppna filer; de skickar bilden i stället.
- **Ljust eller mörkt**: `theme = "light"`, eller `"system"` för att följa skrivbordet. Du kan också [göra egna teman](docs/themes.md).
- **Ligaturer**, så att `=>` och `!=` ritas som ett tecken, slås på med `ligatures = true`. De följer inte med typsnittet som är valt från början; Fira Code och JetBrains Mono har dem.
- **Över SSH** visar titeln vilken server du är på, och du kan öppna en ny flik på samma server. Med `ssh_integration = true` fungerar *Förklara* och kommandomärkena där också, [utan att något sparas på servern](docs/handbook.md#över-ssh).
- **Allt nås med tangentbordet.** Från panelen och sökrutan räcker Tab. En ram visar var du är. Prova det tillsammans med en skärmläsare som Orca: den får läsa det som skrivs ut, panelen, menyerna och inställningarna.
- **Språket** följer systemets: svenska eller engelska. Du kan [lägga till ett eget](docs/languages.md).
- **Om terminalen kraschar** sparas en rapport i `~/.local/state/ai-terminal/`, och nästa gång du öppnar den får du veta var. Rapporten skickas aldrig någonstans.

`ai-terminal -e KOMMANDO …` kör ett kommando i stället för skalet. De vanligaste inställningarna ändrar du med Ctrl+, i fönstret. De och alla andra ligger i `~/.config/ai-terminal/config.toml`; [packaging/config.toml](packaging/config.toml) visar alla med sina standardvärden. De gäller så snart filen sparas, och fönstret rör inte dina kommentarer.

[Handboken](docs/handbook.md) beskriver mer, och [Säkerhet](docs/security.md) vad text i terminalen kan och inte kan göra. Vad som är tänkt härnäst står i [färdplanen till 2.0.0](docs/ROADMAP.md).

## Koden

| Fil | Innehåll |
| --- | --- |
| `src/session.rs`, `shell.rs`, `ssh.rs` | Skalet, dess PTY och trådarna som läser den, och skal på servrar |
| `src/stream.rs` | Den snabba vägen förbi tolken för vanlig text |
| `src/marks.rs`, `blocks.rs`, `commands.rs` | Var kommandon börjar och slutar, och vad som går att göra med dem |
| `src/search.rs`, `hints.rs` | Sökningen, och valet av länkar och sökvägar |
| `src/view.rs`, `text.rs`, `custom_glyphs.rs` | Rutnätet, texten och ramtecknen |
| `src/saved.rs` | Flikarna och rutorna från förra gången |
| `src/sets.rs` | Uppsättningar som har sparats under ett namn |
| `src/crash.rs` | Rapporten när något gått fel |
| `src/theme.rs`, `desktop.rs` | Färgerna, och om skrivbordet är ljust eller mörkt |
| `src/copy_mode.rs` | Markera text med tangenterna |
| `src/pictures.rs`, `pictures/film.rs` | Bilder i terminalen: kittys protokoll och sixel |
| `src/gfx.rs`, `gfx.wgsl` | Grafikkortet |
| `src/app.rs`, `frame.rs`, `panel.rs`, `ui.rs`, `field.rs` | Fönstret, menyerna och agentens panel |
| `src/tabs.rs`, `layout.rs` | Flikarna och rutorna |
| `src/keys.rs`, `palette.rs` | Kommandona, deras tangenter och listan över dem |
| `src/reach.rs`, `access.rs` | Knapparna med tangentbordet, och det som skärmläsaren får veta |
| `src/settings.rs`, `config.rs` | Inställningarna, i fönstret och i filen |
| `src/words.rs`, `lang/` | Texterna på andra språk |
| `src/agent/` | ACP, frågan, strykningen av hemligheter och svaret |

## Testa

```bash
cargo test
```

En del av testerna hittar på sin indata. `AI_TERMINAL_SECONDS=60 cargo test` provar ny i en minut per test, och varje vecka sker det i GitHub Actions. Går något fel står det vilken `AI_TERMINAL_SEED` som upprepar det.

Agenten kan provas utan goose. `tests/fake_goose.py` behöver Pythonpaketet `websockets`:

```bash
tests/agent.sh target/debug/ai-terminal
```

Fönstret provas i X11 och Wayland, ritat av processorn och av grafikkortet (Vulkan och OpenGL), på egna osynliga skärmar: utseendet, markering, urklipp, tangenter, inställningar, skärmläsare, SSH, agenten, kraschrapporten och att det som körs överlever fönstret. Vad som behövs står överst i filen:

```bash
python3 tests/window.py target/debug/ai-terminal
```

## Typsnitt

Ubuntu Sans och Ubuntu Sans Mono ([UFL](assets/fonts/UFL.txt)) och DejaVu Sans Mono för symboler ([licens](assets/fonts/DejaVu-LICENSE.txt)) följer med i programmet. Emoji och andra skriftspråk tas från systemets typsnitt.

## Licens

[MIT](LICENSE). Tangentreglerna i `src/input.rs` är delvis omarbetade från [Alacritty](https://github.com/alacritty/alacritty) och följer dess licens, [Apache 2.0](LICENSE-ALACRITTY). Samma licens gäller för alacritty_terminal i [`vendor/`](vendor/alacritty_terminal/LICENSE-APACHE). smithay-clipboard har [MIT](vendor/smithay-clipboard/LICENSE). Typsnitten har sina egna licenser, se ovan.
