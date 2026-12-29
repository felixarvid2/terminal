# Vägen till 2.0.0

Ett förslag, skrivet efter 0.2.1. Ordningen är viktigare än numren, och det finns inga datum. Varje version släpps när raden *Klar när* stämmer.

0.6.0 innehåller även det som står under 1.1 och 1.2. De numren släpps inte för sig. 0.7.0 har den egna bakgrundsprocessen från 2.0, och 0.8.0 använder mycket mindre minne. Det som är kvar till 1.0 väntar på daglig användning och riktiga datorer.

Tre regler gäller hela vägen:

- Inget skickas till agenten förrän du ber om det, och hemligheter stryks först.
- Inget kommando körs utan att du har godkänt det.
- Terminalen fungerar fullt ut utan agent.

| Version | Handlar om |
| --- | --- |
| 0.3 | Prova på riktiga datorer |
| 0.4 | Utseende |
| 0.5 | Agenten |
| 0.6 | Tillgänglighet och inställningar |
| 1.0 | Något att lita på |
| 1.1 | SSH |
| 1.2 | Bilder och sparade uppsättningar |
| 2.0 | Terminaler som lever vidare, och agenten i en egen ruta |

## 0.3: Prova på riktiga datorer

Till och med 0.2.0 var allt provat med programvarurendering och en låtsasagent.

- [ ] Prova på ett riktigt grafikkort: AMD, Intel och en laptop med NVIDIA som andra kort
- [ ] Prova i COSMIC, även kopiering vid markering i Wayland
- [x] Prova i KDE Plasma 6: standardterminal, Dolphin, skalning, urklipp och tema. Gjort i Debian sid utan grafikkort, och 0.8.0 är provad på ett riktigt KDE-skrivbord
- [ ] Prova i PikaOS självt
- [ ] Prova agenten mot en riktig `goose serve`
- [x] Fönstertester i CI: starta i Xvfb, weston och KWin, markera, kopiera, klistra in, dra filer och jämför skärmbilder
- [x] Skriv en kraschrapport till en lokal fil och berätta var den ligger. Den skickas aldrig någonstans

**Klar när** listan *Inte provad än* i releasetexten är tom och fönstertesterna körs på varje PR.

## 0.4: Utseende

Till och med 0.2 gick bara färgerna i rutnätet att ändra, och program som frågade fick alltid svaret att temat var mörkt.

- [x] Ljust tema, och ett val som följer skrivbordets. Program som frågar får veta vilket det är, även när det ändras
- [x] Teman i [egna filer](themes.md) som även färgar rubrikraden, flikarna och panelen
- [x] Ligaturer för typsnitt som har dem, avstängda från början

**Klar när** det ljusa temat är läsbart i alla menyer och `src/bench.rs` inte visar att ritningen blivit långsammare.

## 0.5: Agenten

Till och med 0.4 glömde agenten samtalet när anslutningen bröts, och svaren gick inte att markera med musen.

- [x] Markera och kopiera text i svaren
- [x] Fortsätt samtalet efter ett avbrott, om `goose serve` säger att den kan läsa in det igen. Provat med en låtsasagent, inte med en riktig
- [x] Välj flera kommandon och fråga om dem tillsammans
- [x] Granska och ändra frågan innan den skickas
- [x] Fler mönster för hemligheter, med ett test för varje

**Klar när** ett samtal överlever att `goose serve` startas om.

## 0.6: Tillgänglighet och inställningar

- [x] Stöd för skärmläsare: menyerna, panelen och det som skrivs ut i terminalen. Provat över AT-SPI, men inte med Orca och någon som lyssnar
- [x] Nå allt med tangentbordet och se var fokus är
- [x] Ett fönster för de vanligaste inställningarna. Det skriver i samma `config.toml` och rör inte dina kommentarer
- [x] Översättningar i egna filer, så att fler språk än svenska och engelska går att lägga till

**Klar när** det går att köra ett kommando, läsa svaret och fråga agenten med Orca och utan mus.

## 1.0: Något att lita på

Inga nya funktioner.

- [x] Inställningar, kommandonamn och flaggor ändras inte på ett sätt som kräver något av dig före 2.0. [Löftet](handbook.md#det-du-kan-lita-på) gäller från 1.0
- [ ] Ett paketförråd för `apt`, så att nya versioner kommer med systemets uppdateringar. Allt är klart utom nyckeln, som du skapar och [slår på](apt.md)
- [x] Paket för arm64
- [x] Slumpade tester av tolken, bilderna och svaren från agenten, som körs varje vecka
- [x] [En genomgång av säkerheten](security.md): urklipp, länkar, bilder, inklistring och agenten
- [x] [En handbok](handbook.md) utöver README

**Klar när** 0.6 har använts dagligen i en månad utan krasch.

## 1.1: SSH

- [x] Se var kommandon börjar och slutar även över SSH, utan att lämna filer på servern. Slås på med `ssh_integration = true`
- [x] Ny flik eller ruta på samma server som den du är i
- [x] Visa tydligt vilken dator rutan är på, och berätta det för agenten

**Klar när** *Förklara* fungerar likadant för ett kommando på en server.

## 1.2: Bilder och sparade uppsättningar

- [x] Rörliga bilder i kittys protokoll. De pausas när de inte syns
- [x] Spara en uppsättning flikar, rutor och kommandon under ett namn, och öppna den igen

**Klar när** en rörlig bild utanför synfältet inte kostar någon processortid.

## 2.0: Terminaler som lever vidare

Till och med 0.6 dog skalen med fönstret. Nu finns en egen bakgrundsprocess som håller i dem. Fönstret läser och skriver direkt till skalen som förut, så att inget blir långsammare. Det är en så stor ändring att den får ett eget huvudnummer.

**Terminaler som lever vidare**

- [x] Fortsätt där du var när fönstret har stängts eller kraschat
- [x] Lista, återuppta och avsluta det som kör i bakgrunden
- [ ] Samma sak på en server över SSH, efter att nätet har brutits. Det kräver att något installeras på servern
- [x] Uppdatera terminalen utan att avsluta det som körs
- [x] Dra en flik ut till ett nytt fönster, eller flytta den till ett annat med ett kommando

**Agenten i en egen ruta**

- [ ] Agenten arbetar i en ruta du ser och kan ta över eller stoppa när som helst
- [ ] Du får en plan först och godkänner den. Kommandon som tar bort eller skriver över något godkänns alltid ett i taget
- [ ] En logg över vad agenten körde och vad som hände

**Från 1.x**

- [ ] Gamla inställningar läses in och skrivs om automatiskt, med en kopia av den gamla filen
- [x] Bakgrundsprocessen går att stänga av, så att allt avslutas med fönstret som i 1.x

**Klar när** ett bygge på en timme överlever att fönstret kraschar, och att skriva känns lika snabbt som i 1.2 enligt `tests/speed.py`.

## Avgör innan 2.0 börjar

- Avgjort: bakgrundsprocessen är terminalens egen, inte `tmux` eller `zellij`. Då följer bilder och kommandomärken med.
- Klarar `goose serve` att arbeta i en ruta som terminalen äger, eller behöver lfs ändras först?

## Ingår inte

- Ett konto, synk via molnet eller statistik som skickas iväg
- Windows och macOS
- Ett system för insticksprogram
