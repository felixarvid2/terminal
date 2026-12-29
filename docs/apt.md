# Uppdateringar med apt

Med paketförrådet kommer nya versioner av terminalen med systemets övriga uppdateringar. Det finns för `amd64` och `arm64`, och de tre senaste versionerna ligger där.

## Lägg till förrådet

Det görs en gång:

```bash
sudo apt install curl
sudo curl -fsSo /usr/share/keyrings/ai-terminal.gpg https://felixarvid2.github.io/terminal/ai-terminal.gpg
```

```bash
echo "deb [signed-by=/usr/share/keyrings/ai-terminal.gpg] https://felixarvid2.github.io/terminal stable main" | sudo tee /etc/apt/sources.list.d/ai-terminal.list
```

```bash
sudo apt update && sudo apt install ai-terminal
```

Nyckelns fingeravtryck är `4524 FE71 1962 D689 0BB4 BF36 6675 EF31 1D8F 685F`. Du ser det med `gpg --show-keys /usr/share/keyrings/ai-terminal.gpg`.

När en ny version har installerats fortsätter öppna fönster med den gamla. Välj *Starta om fönstret och låt programmen fortsätta* i Ctrl+Shift+P.

Vill du ta bort förrådet igen räcker det att ta bort de två filerna och köra `sudo apt update`.

## Så är det uppsatt

Förrådet görs av `packaging/apt.sh` i jobbet `apt` i `.github/workflows/release.yml`. Vid varje släpp skrivs det under och läggs i grenen `gh-pages`, som GitHub Pages visar. Så slogs det på, om det behöver göras om:

1. Skapa en nyckel som bara används till detta. Utan lösenord, eftersom GitHub ska kunna skriva under:

   ```bash
   gpg --quick-gen-key "ai-terminal apt" ed25519 sign never
   ```

2. Spara en kopia av nyckeln på ett säkert ställe. Försvinner den måste alla som har lagt till förrådet hämta en ny.

   ```bash
   gpg --armor --export-secret-keys "ai-terminal apt"
   ```

3. Lägg in samma text som hemligheten `APT_KEY`: *Settings → Secrets and variables → Actions*. På fliken *Variables* lägger du till `APT` med värdet `true`.
4. Släpp en version. Jobbet `apt` lägger då förrådet i grenen `gh-pages`, med de tre senaste versionerna.
5. Välj grenen `gh-pages` under *Settings → Pages*.
