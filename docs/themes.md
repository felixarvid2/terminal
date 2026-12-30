# Färger och teman

Du kan välja mörkt, ljust eller systemets GTK-tema med Ctrl+komma. Samma val finns i `~/.config/ai-terminal-blood/config.toml`.

```toml
[colors]
theme = "system"
when_dark = "kvall"
when_light = "light"
```

En egen färgskala är en TOML-fil i `~/.config/ai-terminal-blood/themes/`. Skapa till exempel `kvall.toml` med följande innehåll.

```toml
background = "#17202a"
foreground = "#e7edf5"
cursor = "#f4ce90"
selection = "#404f65"
palette = [
  "#273443", "#ec838c", "#8fdca1", "#e7cb88",
  "#92bfff", "#cdacf5", "#76cfcf", "#dce3ed",
  "#718198", "#ff9aa1", "#aaedb5", "#f7e1a2",
  "#b1d0ff", "#e2c8ff", "#9aefef", "#f9fbff"
]
```

Paletten är valfri. Anger du den ska den ha sexton färger i ANSI-ordning, först de vanliga och sedan de ljusa. Färger direkt under `[colors]` i `config.toml` har företräde. För att alltid använda ditt tema väljer du `theme = "kvall"`.

För att göra svag text lättare att läsa kan du välja `minimum_contrast = 4.5` under `[terminal]`. Standardvärdet är 1.0.
