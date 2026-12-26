# Fler språk

Terminalen väljer språk efter systemet (`LC_ALL`, `LC_MESSAGES` eller `LANG`). Programmet är skrivet på engelska, och svenskan ligger i [lang/sv.toml](../lang/sv.toml).

Så lägger du till ett språk, till exempel tyska:

1. Kopiera `lang/sv.toml` till `~/.config/ai-terminal/languages/de.toml`.
2. Översätt det som står till höger om likhetstecknet. Det till vänster är den engelska texten och ska stå kvar.
3. Starta om terminalen.

- `{name}` och liknande ord byts mot något annat. De ska finnas kvar i översättningen, men får stå var som helst i meningen.
- En text som saknas visas på engelska.
- Filen heter som början på språkets namn i systemet: `de` för `de_DE.UTF-8`. En fil som heter `pt_BR.toml` läses efter `pt.toml` och behöver bara ha med det som skiljer.
- En egen `sv.toml` går före den svenska som följer med.

Ska språket följa med programmet läggs filen i `lang/`, med en rad i `LANGUAGES` i `src/words.rs`. `cargo test` visar om någon text saknas.
