# Interface sounds

Setup's interaction sounds, rendered from [Ruido](https://ruido.ana.sh/)
([source](https://github.com/AnaArsonist/ruido), `@anaarsonist/ruido` 0.1.0) with its default
`glass` theme at normal emphasis: each cue went through `renderToBuffer` at 44.1 kHz, was written
as 16-bit stereo PCM, and was raised by the same 3× gain so the set keeps its relative levels.

| File | Ruido cue | Used for |
| --- | --- | --- |
| `tap.wav` | tap | Buttons and moving between steps |
| `select.wav` | select | Picking an option: sidebar side, accent, search engine |
| `toggle.wav` | toggle | Switches |
| `open.wav` | open | Starting an import, entering the browser |
| `close.wav` | close | Leaving a finished import |
| `success.wav` | success | An import that arrived |
| `error.wav` | error | An import that failed |

Ruido is distributed under the MIT License:

```
MIT License

Copyright (c) 2026 ruido contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
