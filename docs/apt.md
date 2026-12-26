# Uppdateringar med apt

Med ett paketförråd kommer nya versioner av terminalen med systemets övriga uppdateringar. Allt som behövs finns i `packaging/apt.sh` och i jobbet `apt` i `.github/workflows/release.yml`, men det är avstängt tills nyckeln finns.

## Slå på det

Det här görs en gång, av den som äger repot.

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

## Använda det

```bash
sudo curl -fsSo /usr/share/keyrings/ai-terminal.gpg https://felixarvid2.github.io/terminal/ai-terminal.gpg
```

```bash
echo "deb [signed-by=/usr/share/keyrings/ai-terminal.gpg] https://felixarvid2.github.io/terminal stable main" | sudo tee /etc/apt/sources.list.d/ai-terminal.list
```

```bash
sudo apt update && sudo apt install ai-terminal
```
