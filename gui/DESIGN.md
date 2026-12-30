# Design

Reference: the Fast Anything terminal console and fastanything.com. The GUI looks like the tool.

## Colors
| Role | Value |
| --- | --- |
| Background | `#0e1012` |
| Panel | `#16191c` |
| Terminal | `#090a0b` |
| Border | `#2a2f34` |
| Text (ivory) | `#f3f0e7` |
| Muted | `#a1a5a9` |
| Accent (coral) | `#ff6a2b` |
| Command preview, links (mint) | `#53d9ae` |
| Warnings (amber) | `#ffc465` |

Output keeps the colors the CLI sends.

## Fonts and spacing
System sans for the interface. Cascadia Mono, Consolas or the system monospace for commands and
output. 4, 8, 12 and 16 px steps. Corners 6 to 10 px.

## Layout
Three columns: commands, form, output. Below 900 px the web page stacks them.
The mark is `docs/assets/mark.svg`.

## Do not
- No gradients, glass effects, emoji or decorative icons.
- Coral marks the one main action and the current command, nothing else.
- Never hide the exact command that will run.
