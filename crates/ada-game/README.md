# ADA Game

A standalone 960×540 2D runtime for JSON levels. Move with the arrow keys or WASD, collect every item, and reach the exit. Press Escape to close the window.

```sh
ada-game level.json
ada-game --export ./dist level.json
```

Export writes the executable, `level.json`, and `README.md` to the destination. Choose a directory where those names are available. The export runs on the same platform as the source executable and does not require ADA.

## Level format

Coordinates are in pixels from the top-left of the canvas. Player, items, and exit are 32×32. Wall width and height are given in pixels.

```json
{
  "player": { "x": 48, "y": 48 },
  "walls": [{ "x": 180, "y": 0, "w": 32, "h": 360 }],
  "items": [{ "x": 112, "y": 320 }, { "x": 720, "y": 160 }],
  "exit": { "x": 880, "y": 480 }
}
```

## Licenses

[Bevy](https://github.com/bevyengine/bevy) is available under MIT or Apache-2.0. Its built-in Fira Mono font is licensed under the SIL Open Font License 1.1. See [LICENSES.md](LICENSES.md) for the notices included with each export.
