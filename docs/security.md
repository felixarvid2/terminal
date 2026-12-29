# Säkerhet

Det som visas i en terminal kan komma från vem som helst: en server, en fil du skriver ut eller en webbsida du kopierade från. Den här sidan säger vad sådan text kan och inte kan göra här. Genomgången gjordes inför 1.0.

## Urklipp

- Program kan lägga text i urklipp (OSC 52), även från en server. Det går bara från rutan du använder i fönstret du använder, och högst 32 kB text åt gången. Längre text läggs inte dit alls. `clipboard_write = false` stänger av det.
- Program kan aldrig läsa urklipp.

## Inklistring

- Kontrolltecken tas bort ur det du klistrar in. De kan annars avsluta inklistringen i förtid, sudda det du ser eller trycka på tangenter åt dig.
- Tar programmet emot text rad för rad frågar fönstret först och visar de första raderna. Moderna skal gör inte det, så där ligger texten kvar på prompten tills du trycker Enter. Fönstret frågar kärnan om programmet läser rad för rad, så en utskrift kan inte påstå något annat.
- På en server eller i en container syns det inte härifrån. Där går fönstret efter hur skalet beter sig: bash, zsh och fish säger att de tar emot inklistrad text innan du har tryckt Enter, och tar tillbaka det medan ett kommando körs. Sägs det först efter ett kommando i ett enkelt skal, som `dash` eller BusyBox, var det en utskrift, och då frågar fönstret. Det kan ändå luras av servern själv, av två utskrifter efter varandra som är gjorda för det, och i ett enkelt skal inne i `tmux` eller `screen`.
- Filer som du drar hit blir sökvägar inom citattecken. En fil med kontrolltecken i namnet skrivs inte, eftersom en radbrytning annars kunde köra ett kommando. En fil på en annan dator skrivs som adress, inte som en sökväg på den här. En webbadress blir också ett ord inom citattecken, så att inget i den kan köras. Annan text som du drar hit behandlas som inklistrad.

## Länkar

- Bara `http`, `https` och `mailto` öppnas och bara när du håller Ctrl och klickar.
- Ett program kan ge en länk en annan text än adressen. Då visas adressen i kanten av rutan när du håller Ctrl över länken. Dolda tecken visas med sina nummer. Bokstäver i datornamnet som kan förväxlas med andra visas som i nätets egen form (`xn--…`), även när texten är densamma som adressen.

## Bilder

- Ett program kan inte be terminalen att läsa en fil. Det får skicka själva bilden. Filnamn besvaras lika vare sig filen finns eller inte.
- Bildernas storlek och minnet de tar är begränsade, även för rörliga bilder. De spelas bara upp när de syns.
- En bild som inte är färdig får ta högst 48 MB. Kommer det mer kastas den, och likaså om inget mer har kommit på 30 sekunder.

## Sparade uppsättningar

- Kommandona i en uppsättning körs när du öppnar den. Öppna bara filer du har skrivit eller läst själv.
- Kommandon med lösenord eller nycklar i sparas inte. Reglerna är desamma som för frågor till agenten.
- Filerna kan bara läsas av dig.

## Det som körs i bakgrunden

- En process håller i terminalerna så att de överlever fönstret. Den startas av fönstret, körs som du och avslutas när det inte finns något kvar att hålla i. `keep = "never"` stänger av den.
- Den nås bara genom en katalog under `$XDG_RUNTIME_DIR` som bara du kommer åt, aldrig över nätet. Program som körs som du kan nå den, precis som de redan kan läsa dina filer.
- Det som har skrivits ut finns i minnet så länge terminalen finns, även utan fönster. Det skrivs aldrig till en fil, men kan hamna i datorns växlingsutrymme (swap) som allt annat i minnet.
- Program utan fönster kan inte ändra urklipp eller visa aviseringar.

## Titlar, aviseringar och svar

- Titlar kortas av och tecken som döljer eller vänder text tas bort. Fönstrets titel kan inte läsas tillbaka av ett program.
- Aviseringar visas som ren text och kortas av.
- Terminalen svarar på en del frågor från program, till exempel om färger och storlek. Svaren innehåller ingen text som programmet har valt.

## SSH

- Med `ssh_integration = true` skickas skript till servern, för att märka ut kommandon där. De körs som du, läser dina vanliga skalfiler och sparar inget. I processlistan på servern syns de som ett långt kommando medan du loggar in.
- Servern får inget veta om den egna datorn.
- Servernamnet i titeln läses ur argumenten till `ssh` på den egna datorn, så att en server inte kan ge sig ut för att vara en annan.

## Agenten

- Inget skickas förrän du ber om det och då bara till `goose serve`. Goose skickar i sin tur frågan till modellen du har valt där.
- Lösenord och nycklar stryks innan. Reglerna känner igen vanliga mönster, inte alla hemligheter: till exempel inte kolumner i en CSV-fil eller det som är kodat som base64. Slå på `review` om du vill läsa allt först.
- Ett kommando som agenten föreslår läggs på prompten. Kontrolltecken och osynliga tecken är borta. Du trycker Enter själv.
- Vill agenten använda ett verktyg ser du alla argument. Osynliga tecken visas med sina nummer. Är texten mycket lång står det hur mycket som har utelämnats.
- *Tillåt alltid* sparas av goose och gäller även senare samtal.
- Utskriften från ett kommando kan innehålla text som försöker lura agenten. Därför bestämmer du över både kommandon och verktyg. Fönstret varnar också för kommandon som tar bort eller skriver över något. Det är en hjälp för ögat: den som vill kan skriva ett farligt kommando så att varningen uteblir.
- Mycket långa svar kortas av, så att ett program som utger sig för att vara goose inte kan fylla minnet.
- Hemligheten till goose skickas okrypterad. Det är ofarligt på den egna datorn, där goose lyssnar från början. Sätt inte `host` i `/etc/ai/agent.toml` till en dator på nätet.

## Det som sparas

- `restore_tabs` sparar flikarnas namn och kataloger, aldrig kommandon eller utskrifter.
- En kraschrapport säger var i programmet det hände. Den ligger kvar på datorn.

## Programmet

- Paketet byggs av GitHub Actions från `main`, med låsta versioner av allt som ingår. Varje version har en fil `SHA256SUMS`.
- Tolken, bilderna och agentens svar provas varje vecka med påhittad indata (`.github/workflows/chance.yml`).

## Har du hittat ett säkerhetshål?

Beskriv det inte i en öppen issue. Använd *Security → Report a vulnerability* i repot, om det alternativet finns, eller skriv bara att du vill komma i kontakt.
