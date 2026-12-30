Första förhandsversionen av [AI Terminal i Blood](https://github.com/felixarvid2/terminal/tree/blood-v0.1.0). Den kan installeras bredvid den vanliga AI Terminal. Paketet heter `ai-terminal-blood` och har egna inställningar, egna sessioner och en egen ikon. Den stabila Rust-versionen och dess apt-förråd påverkas inte.

## Installera

Hämta [amd64 för x86-64](https://github.com/felixarvid2/terminal/releases/download/blood-v0.1.0/ai-terminal-blood_0.1.0_amd64.deb) eller [arm64 för 64-bitars ARM](https://github.com/felixarvid2/terminal/releases/download/blood-v0.1.0/ai-terminal-blood_0.1.0_arm64.deb). Paketen är byggda för Debian 13 och använder bibliotek som också finns i Ubuntu 24.04. Kör i katalogen där du sparade filen.

```sh
sudo apt install "./ai-terminal-blood_0.1.0_$(dpkg --print-architecture).deb"
ai-terminal-blood
```

För att kontrollera hämtningen kan du även spara `SHA256SUMS` i samma katalog och köra `sha256sum --check --ignore-missing SHA256SUMS` före installationen.

## Prova

- Tryck **Ctrl+Shift+P** för alla kommandon. Dela en ruta med **Ctrl+Shift+D** och sök i historiken med **Ctrl+Shift+F**.
- Välj `leave-window` i kommandopaletten för att lämna programmen igång. Nästa fönster kan ta över samma skal. Se [guiden till sessioner och sparade flikar](https://github.com/felixarvid2/terminal/blob/blood-v0.1.0/README.md#flikar-och-processer).
- Med en lokal Goose-agent kan **Ctrl+Shift+E** förklara ett misslyckat kommando. **Ctrl+Enter** i agentpanelen visar texten före sändning. Du kan använda terminalen utan agent.
- Växla mellan CPU och OpenGL i **Ctrl+komma**. CPU är standard. Den här versionen har inget Vulkan-läge eller manuellt val av grafikkort.

## Om portningen och testerna

[Blood 0.0.27](https://blood-lang.org/) med `vt` och `pty` sköter terminalen och skalen. C-koden kopplar programmet till bland annat GTK 3, Pango, Cairo, OpenGL och libsoup.

38 Blood-tester gick igenom i optimerat läge. På Debian 13 med **amd64** provades X11, Wayland, AT-SPI, delade rutor, bakgrundssessioner, bildvisning och filsläpp i bash, zsh, fish och dash. OpenGL provades med Mesa llvmpipe. **arm64** provades under QEMU med kommandoraden, en riktig PTY och ett separat startat GTK-fönster som återanslöt till samma skal. Agenttesterna använde en [lokal testagent](https://github.com/felixarvid2/terminal/blob/blood-v0.1.0/tests/fake_goose.py).
