# pwn-term

Native terminal with split panes for Windows and Linux

<picture>
  <source media="(prefers-reduced-motion: reduce) and (prefers-color-scheme: light)" srcset="docs/assets/cover-light.png">
  <source media="(prefers-reduced-motion: reduce)" srcset="docs/assets/cover-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/cover-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cover-dark.svg">
  <img src="docs/assets/cover-dark.svg" alt="A folded steel prompt and orange cursor reflected in an alpine lake at sunrise">
</picture>

## Quick start

Download the [Windows or Linux build](https://github.com/Real-Fruit-Snacks/pwn-term/releases/latest)
for x86-64 and extract the archive. Add the folder containing the executable
to your PATH, then open a terminal and start a local shell.

```sh
pwn-term --backend local
```

Press **Ctrl+Shift+D** to open a second pane beside the first.
Use **Ctrl+Shift+Z** to zoom the focused pane and press it again to return.

## In the terminal

- Give each project a tab and split its panes side by side or top to bottom.
- Find text in the visible pane with **Ctrl+Shift+F**.
- Switch between Dawn, Steel and Day with **Ctrl+Shift+L**.
- Save a session as an asciicast file and a timed text transcript.
- Work independently or show local workspace status from `pwn-broker`.

## Pwn handbook

[Broker](https://real-fruit-snacks.github.io/pwn-broker/) · **Term** · [Shop](https://real-fruit-snacks.github.io/pwn-shop/) · [Playbooks](https://real-fruit-snacks.github.io/pwn-playbooks/) · [Report](https://real-fruit-snacks.github.io/pwn-report/)

Term works on its own. Visit [Broker](https://real-fruit-snacks.github.io/pwn-broker/) for the workspace guide.

## Documentation

- [Interactive preview, shortcuts and downloads](https://real-fruit-snacks.github.io/pwn-term/)
- [Usage and keyboard controls](docs/USAGE.md)
- [Configuration and themes](docs/CONFIGURATION.md)
- [Optional local integration](docs/IPC.md)
- [Build from source](CONTRIBUTING.md)
- [Changelog](CHANGELOG.md)
- [Issues](https://github.com/Real-Fruit-Snacks/pwn-term/issues)

## License

[MIT](LICENSE)
