# Teman

`theme` i `[colors]` i `~/.config/ai-terminal/config.toml` väljer färgerna:

| Värde | Betyder |
|---|---|
| `"dark"` | Det mörka temat. Det gäller om inget annat är valt |
| `"light"` | Det ljusa |
| `"system"` | Ljust eller mörkt som skrivbordet, och byter när det byter |
| `"gruvbox"` | Din egen fil `~/.config/ai-terminal/themes/gruvbox.toml` |

Temana byts så fort filen sparas. Med `"system"` väljer `when_dark` och `when_light` vilka två teman som används:

```toml
[colors]
theme = "system"
when_dark = "gruvbox"
when_light = "light"
```

`"system"` frågar skrivbordet genom xdg-desktop-portal, som finns i COSMIC, GNOME och KDE. Finns ingen portal blir det mörkt.

Färger som står direkt i `[colors]` går före temats.

## Egna teman

Det räcker med en bakgrund och en textfärg. Rubrikraden, flikarna, menyerna och panelen får färger som passar till, och texten i dem hålls läsbar.

```toml
# ~/.config/ai-terminal/themes/gruvbox.toml
background = "#282828"
foreground = "#ebdbb2"
cursor = "#fe8019"
selection = "#504945"
# De 16 färgerna: svart, röd, grön, gul, blå, magenta, cyan och vit, sedan de ljusa.
palette = [
    "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
    "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
]

# Bara om du vill bestämma själv. Det här ändras exakt som du skriver.
[window]
title_bar = "#1d2021"
```

Namnen i `[window]`:

| Namn | Var |
|---|---|
| `title_bar`, `title`, `icon`, `separator` | Rubrikraden |
| `minimize`, `maximize`, `close` | De runda knapparna |
| `tab_bar`, `tab_active`, `tab_hover`, `tab_text`, `tab_text_active`, `tab_close` | Flikarna. Panelen har samma botten som flikraden |
| `popup`, `line`, `shade` | Menyer, linjer och det som skuggas bakom en ruta |
| `text`, `dim` | Text i menyer och panel, och den svagare |
| `surface`, `surface_high`, `on_color` | Knappar, den markerade raden, och text på blått och rött |
| `well` | Bakom kod i agentens svar |
| `yellow`, `green`, `red`, `blue`, `mauve`, `peach` | Varningar, lägen, länkar och kod |
| `found`, `found_current`, `found_text` | Sökträffar |

Är något fel i filen säger fönstret vad, och det mörka temat används så länge.
