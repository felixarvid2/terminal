# ai-terminal i AI-native LFS

`lfs.patch` lägger till terminalen i [felixarvid2/lfs](https://github.com/felixarvid2/lfs):

- receptet `recipes/ai-terminal`, låst till en commit här, som `kladd`
- `ai-terminal` först bland terminalerna som launchern (`ai <fråga>`) och Systempanelen (*Fråga agenten*) öppnar. COSMIC Terminal är kvar som reserv
- `ai-terminal` bland paketen i `tools/cosmic/install-all.sh`
- texterna i `README.md` och `docs/`

Kör i en klon av lfs, med sökvägen till den här katalogen:

```bash
git apply --index ../terminal/packaging/lfs/lfs.patch
```

Bygg och installera sedan:

```bash
sudo lpkg install ai-terminal
```

Uppgradera genom att ändra `version` och `commit` i `recipes/ai-terminal/recipe.toml`.
