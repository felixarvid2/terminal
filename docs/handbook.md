# Handbok

[README](../README.md) visar de vanligaste tangenterna och vad som ingår. Här står hur det används, och vad du kan lita på när en ny version kommer.

- [Kommandona du har kört](#kommandona-du-har-kört)
- [Flikar och rutor](#flikar-och-rutor)
- [Kopiera och klistra in](#kopiera-och-klistra-in)
- [Söka och hitta](#söka-och-hitta)
- [Agenten](#agenten)
- [Över SSH](#över-ssh)
- [KDE Plasma och PikaOS](#kde-plasma-och-pikaos)
- [Inställningar](#inställningar)
- [Om något inte fungerar](#om-något-inte-fungerar)
- [Det du kan lita på](#det-du-kan-lita-på)
- [Alla kommandon](#alla-kommandon)

## Kommandona du har kört

Terminalen vet var varje kommando börjar och slutar i bash, zsh och fish. Därför kan du:

- gå mellan kommandona med Alt+PgUp och Alt+PgDn,
- kopiera hela utskriften från det senaste med Ctrl+Shift+Alt+C,
- se i kanten och i rullningslisten vilka som misslyckades,
- få besked när ett långt kommando är klart.

Skalets egna filer ändras inte. Vill du inte ha det sätter du `shell_integration = false`.

Utskriften som har rullat ur bild ligger kvar, från början 10 000 rader (`scrollback`). Ctrl+Shift+H öppnar allt i `$PAGER`.

## Flikar och rutor

Ctrl+Shift+T öppnar en flik och Ctrl+Shift+D delar rutan. Nya flikar och rutor börjar i samma katalog som den du är i. Dra i kanten mellan två rutor för att ändra storleken, eller använd Ctrl+Shift+Alt och en pil.

Kör du samma sak på flera ställen kan du skriva i alla flikens rutor samtidigt: välj *Skriv i flikens alla rutor samtidigt* bland kommandona (Ctrl+Shift+P).

`restore_tabs = true` öppnar flikarna och rutorna från förra gången i samma kataloger.

### Spara en uppsättning

Välj *Spara flikar, rutor och kommandon under ett namn* bland kommandona. Då sparas alla flikar i fönstret med rutor, kataloger och det som körs just nu. *Öppna sparade flikar* öppnar dem igen bredvid de flikar du har, och `ai-terminal --set NAMN` öppnar dem i ett nytt fönster.

Kommandona körs när du öppnar uppsättningen. De skrivs in vid prompten, så skalet finns kvar när de är klara. Ett kommando du började med ett mellanslag sparas inte, och inte heller ett som innehåller ett lösenord eller en nyckel. En ruta med en server öppnar en ny anslutning.

Varje uppsättning är en fil i `~/.config/ai-terminal/sets/` som du kan ändra själv:

```toml
[[tab]]
name = "koden"
part = 0.7                                       # den första rutan får 70 %
beside = [
  { cwd = "~/kod", command = "nvim ." },
  { below = [
    { cwd = "~/kod", command = "cargo watch" },
    { cwd = "~/kod" },
  ] },
]

[[tab]]
cwd = "~"
command = "htop"
```

`beside` lägger rutor bredvid varandra och `below` under varandra. Ta bort filen för att ta bort uppsättningen.

### När fönstret stängs

Stänger du ett fönster eller en flik där ett program körs får du välja: *Låt det fortsätta* eller *Avsluta*. Det som fortsätter gör det utan fönster, och nästa fönster du öppnar från menyn tar fram det igen med flikar, rutor, utskrifter och bilder. Detsamma händer om fönstret kraschar.

| Du vill | Kommandot |
| --- | --- |
| stänga utan att avsluta | *Stäng fönstret och låt programmen fortsätta*, eller samma sak för fliken |
| se vad som finns och välja | *Visa det som körs i bakgrunden* |
| avsluta något där | *Avsluta något av det som körs i bakgrunden* |
| byta till en nyinstallerad version | *Starta om fönstret och låt programmen fortsätta* |
| dela upp ett fönster | dra ut fliken ur fönstret, eller *Flytta fliken till ett nytt fönster* |

I ett annat skal finns `ai-terminal --list`, `--resume NUMMER` och `--end NUMMER`.

`keep` under `[terminal]` bestämmer hur det blir: `"ask"` frågar, `"always"` låter allt fortsätta utan att fråga och `"never"` avslutar det, även vid en krasch. Ett fönster där skalen bara väntar på dig stängs som vanligt, för där finns inget att förlora.

Bra att veta:

- Allt ligger i datorns minne. Det försvinner när du loggar ut eller startar om datorn.
- Samtalet med agenten följer inte med.
- Kraschar två fönster i rad med samma innehåll börjar nästa tomt. Det gamla finns kvar i listan.

## Kopiera och klistra in

Det du markerar kopieras direkt. Dubbelklick tar ett ord och trippelklick en rad, och med Alt markerar du ett block. Använder programmet musen självt, som `htop`, håller du Shift.

Utan mus: Ctrl+Shift+X, flytta med pilarna, `v` för att börja markera och Enter för att kopiera.

Ctrl+Shift+V klistrar in. Skulle texten köras direkt frågar fönstret först.

Dra filer från filhanteraren till terminalen så skrivs sökvägarna på kommandoraden, med citattecken där det behövs. I Wayland hamnar de i rutan där du släpper dem, och det går även att dra text. I X11 går det bara med filer, och de hamnar i den aktiva rutan. En fil med radbrytning eller andra kontrolltecken i namnet skrivs inte, för då kunde ett filnamn köra ett kommando.

## Söka och hitta

Ctrl+Shift+F söker i allt som har skrivits ut. Ctrl+Shift+Mellanslag sätter bokstäver på länkar, sökvägar, hashar och adresser som syns: skriv bokstäverna så öppnas länken, och annat kopieras. Med en stor bokstav hamnar det på kommandoraden i stället.

## Agenten

Agenten är `goose serve` på den egna datorn, installerad enligt [lfs](https://github.com/felixarvid2/lfs). Utan den fungerar allt annat som vanligt. `enabled = false` under `[agent]` tar bort knapparna.

- Ctrl+Shift+E frågar om det du markerat, annars om det senaste felet.
- Ctrl+Shift+A öppnar panelen, där du skriver egna frågor.
- Ctrl+Enter visar frågan som den kommer att skickas, så att du kan ändra den.

Vad som skickas och vad agenten får göra står i [Säkerhet](security.md).

Agenten läser `/etc/ai/agent.toml` och hemligheten i `/etc/ai/client/goose-secret`. `AI_AGENT_CONFIG` och `AI_ACP_SECRET` i miljön går före.

## Över SSH

Kör rutan `ssh` står servern i titeln. Har fliken flera rutor står den även i rutans hörn. *Samma server: ny flik* och *Samma server: ny ruta till höger* finns bland kommandona och i högerklicksmenyn. De ansluter en gång till med samma argument.

Med `ssh_integration = true` under `[terminal]` märks kommandona ut på servern också. *Förklara*, kopiering av utskrifter och hopp mellan kommandon fungerar då likadant där, och agenten får veta vilken server det gäller. En ny flik på samma server börjar i samma katalog.

Så här går det till:

- Det gäller när du skriver `ssh server` i ett skal här och servern har bash 4.4, zsh eller fish. Alla andra anrop av `ssh` går igenom orörda, liksom `git`, `scp` och `rsync`.
- Det som behövs skickas i själva kommandot till servern. Inga filer blir kvar där.
- En router eller annan utrustning utan vanligt skal förstår inte kommandot. Skriv `command ssh router` för dem.
- Startar du `tmux` eller ett annat skal på servern märks inte kommandona i det.

Slipp skriva lösenordet igen för varje ny flik genom att låta dem dela anslutning, i `~/.ssh/config`:

```
Host *
    ControlMaster auto
    ControlPath ~/.ssh/%C
    ControlPersist 10m
```

## KDE Plasma och PikaOS

PikaOS bygger på Debian, så `.deb`-filen installeras [som vanligt](../README.md#installera). Terminalen finns sedan i programstartaren.

Konsole, som på svenska bara heter *Terminal*, är standardterminal i Plasma tills du väljer en annan. Välj ai-terminal i *Systeminställningar* under *Standardprogram*, eller med två kommandon:

```bash
kwriteconfig6 --file kdeglobals --group General --key TerminalApplication ai-terminal
kwriteconfig6 --file kdeglobals --group General --key TerminalService lfs.ainative.Terminal.desktop
```

Därefter öppnar Dolphin den med *Öppna terminal här* (Alt+Skift+F4), i mappen du står i, och program som behöver en terminal startar i den. Panelen inuti Dolphin (F4) är alltid Konsole.

Ctrl+Alt+T hör till Konsole även efter bytet. Ta bort det där och lägg det på ai-terminal i *Systeminställningar* under *Genvägar*.

Med `theme = "system"` under `[colors]` följer färgerna Plasmas ljusa eller mörka tema, även när du byter medan fönstret är öppet. Skalning som 125 % och 150 % fungerar utan inställningar.

Det här är provat i Debian sid, som PikaOS bygger på, med Plasma 6.7 men inte i PikaOS självt.

## Inställningar

Ctrl+, öppnar de vanligaste. Alla finns i `~/.config/ai-terminal/config.toml`. [packaging/config.toml](../packaging/config.toml) beskriver dem med sina standardvärden. En ändring gäller så snart filen sparas. Är något fel säger fönstret vad. De gamla värdena gäller så länge.

Kortkommandon byter du under `[keys]`:

```toml
[keys]
"ctrl+shift+g" = "search"
"ctrl+shift+n" = "none"
```

`"none"` lämnar tangenten till programmet i terminalen. Namnen står [längst ner](#alla-kommandon).

Se också [Teman](themes.md) och [Språk](languages.md).

## Om något inte fungerar

| Problem | Prova |
| --- | --- |
| Fönstret öppnas inte, eller ritas fel | `api = "gpu"` under `[gpu]` i `config.toml`. Då ritar grafikkortet i stället för processorn. Hjälper inte det: `api = "gl"` |
| Fel grafikkort används | `card = "nvidia"` eller en annan del av kortets namn. Det som ritar står i menyn under *Kortkommandon* |
| Agenten svarar inte | `ai-terminal --check` säger vad som är fel |
| *Förklara* visas aldrig | Kommandon märks ut i bash, zsh och fish. Kontrollera att `shell_integration` inte är avslaget |
| Inga aviseringar | Installera `notify-send` (paketet `libnotify-bin`) |
| Texten är svår att läsa | `minimum_contrast = 4.5` under `[terminal]` |
| Tecken saknas | Installera ett typsnitt som har dem, till exempel `fonts-noto` |

Kraschar terminalen sparas en rapport i `~/.local/state/ai-terminal/`. Bifoga den gärna i en [issue](https://github.com/felixarvid2/terminal/issues), och läs igenom den först.

## Det du kan lita på

Från 1.0 och fram till 2.0 gäller:

- En inställning som finns behåller sitt namn, sina värden och sin betydelse. Nya kan komma, och en standard kan ändras om det står i nyheterna för versionen.
- Kommandonas namn, som du använder i `[keys]`, finns kvar. En standardtangent flyttas inte till ett annat kommando.
- Flaggorna fungerar som i dag: `-e` och `--`, `--working-directory`, `--set`, `--check`, `--keys`, `--version` och `--help`.
- Egna teman, språkfiler och sparade uppsättningar går att läsa. Saknas nya färger eller texter används de inbyggda.
- Filerna ligger kvar i `~/.config/ai-terminal/` och `~/.local/state/ai-terminal/`.

Måste något av det ändras för att täppa till ett säkerhetshål står det först i nyheterna. Utseendet, texterna i fönstret och innehållet i det som sparas mellan gångerna ingår inte i löftet.

Med 2.0 läses gamla inställningar in automatiskt.

## Alla kommandon

Samma lista som `ai-terminal --keys`.

| Namn | Tangent | Gör |
| --- | --- | --- |
| `new-tab` | Ctrl+Shift+T | Ny flik |
| `new-window` | Ctrl+Shift+N | Nytt fönster |
| `split-right` | Ctrl+Shift+D | Dela: ny ruta till höger |
| `split-down` | Ctrl+Shift+Alt+D | Dela: ny ruta under |
| `close` | Ctrl+Shift+W | Stäng rutan eller fliken |
| `close-window` | Ctrl+Shift+Q | Stäng fönstret |
| `leave-window` |  | Stäng fönstret och låt programmen fortsätta |
| `leave-tab` |  | Stäng fliken och låt programmen fortsätta |
| `background` |  | Visa det som körs i bakgrunden |
| `end-background` |  | Avsluta något av det som körs i bakgrunden |
| `tab-to-new-window` |  | Flytta fliken till ett nytt fönster |
| `tab-to-window` |  | Flytta fliken till ett annat fönster |
| `restart` |  | Starta om fönstret och låt programmen fortsätta |
| `reopen-tab` | Ctrl+Shift+Alt+T | Öppna den senast stängda fliken igen |
| `rename-tab` |  | Döp om fliken |
| `save-set` |  | Spara flikar, rutor och kommandon under ett namn |
| `open-set` |  | Öppna sparade flikar |
| `previous-tab` | Ctrl+PgUp | Föregående flik |
| `next-tab` | Ctrl+PgDn | Nästa flik |
| `move-tab-left` | Ctrl+Shift+PgUp | Flytta fliken åt vänster |
| `move-tab-right` | Ctrl+Shift+PgDn | Flytta fliken åt höger |
| `tab-1` … `tab-8` | Alt+1 … Alt+8 | Flik 1 … 8 |
| `last-tab` | Alt+9 | Sista fliken |
| `overview` | Ctrl+Shift+O | Översikt över flikarna |
| `pane-left` | Ctrl+Shift+← | Gå till rutan till vänster |
| `pane-right` | Ctrl+Shift+→ | Gå till rutan till höger |
| `pane-up` | Ctrl+Shift+↑ | Gå till rutan ovanför |
| `pane-down` | Ctrl+Shift+↓ | Gå till rutan under |
| `grow-left` | Ctrl+Shift+Alt+← | Flytta rutans kant åt vänster |
| `grow-right` | Ctrl+Shift+Alt+→ | Flytta rutans kant åt höger |
| `grow-up` | Ctrl+Shift+Alt+↑ | Flytta rutans kant uppåt |
| `grow-down` | Ctrl+Shift+Alt+↓ | Flytta rutans kant nedåt |
| `zoom-pane` | Ctrl+Shift+Z | Visa bara den här rutan, eller alla igen |
| `even-panes` |  | Gör rutorna lika stora |
| `broadcast` |  | Skriv i flikens alla rutor samtidigt |
| `server-tab` |  | Samma server: ny flik |
| `server-right` |  | Samma server: ny ruta till höger |
| `server-down` |  | Samma server: ny ruta under |
| `copy` | Ctrl+Shift+C, Ctrl+Insert | Kopiera |
| `paste` | Ctrl+Shift+V | Klistra in |
| `paste-selection` | Shift+Insert | Klistra in det markerade |
| `select-all` |  | Markera allt |
| `search` | Ctrl+Shift+F | Sök |
| `hints` | Ctrl+Shift+Space | Välj en länk, sökväg eller hash med tangenterna |
| `copy-mode` | Ctrl+Shift+X | Markera text med tangenterna |
| `previous-command` | Alt+PgUp | Gå till föregående kommando |
| `next-command` | Alt+PgDn | Gå till nästa kommando |
| `copy-output` | Ctrl+Shift+Alt+C | Kopiera det senaste kommandots utskrift |
| `open-history` | Ctrl+Shift+H | Visa allt i en textvisare |
| `clear` | Ctrl+Shift+K | Rensa skärmen och historiken |
| `page-up` | Shift+PgUp | Bläddra en sida bakåt |
| `page-down` | Shift+PgDn | Bläddra en sida framåt |
| `top` | Shift+Home | Gå till början av historiken |
| `bottom` | Shift+End | Gå till slutet |
| `larger-text` | Ctrl++, Ctrl+= | Större text |
| `smaller-text` | Ctrl+- | Mindre text |
| `normal-text` | Ctrl+0 | Vanlig textstorlek |
| `explain` | Ctrl+Shift+E | Förklara det markerade eller senaste felet |
| `explain-screen` |  | Förklara det som syns |
| `agent` | Ctrl+Shift+A | Agenten |
| `new-conversation` |  | Nytt samtal med agenten |
| `commands` | Ctrl+Shift+P | Alla kommandon |
| `full-screen` | F11 | Helskärm |
| `settings` | Ctrl+, | Inställningar |
| `settings-file` |  | Öppna config.toml |
| `buttons` | Ctrl+Shift+B | Gå mellan knapparna med tangenterna |
| `menu` |  | Huvudmenyn |
| `help` |  | Kortkommandon |
