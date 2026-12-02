# Vectrune Language Support for VS Code

Open Rune documents (`.rune`) and Vect scripts (`.vect`) with syntax
highlighting, line commenting, bracket and quote pairing, and block indentation.
Rune highlighting distinguishes section names and paths, builtins, keywords,
`%ROOT%` and `$NAME$` placeholders, interpolation, and collection delimiters.
Vect highlighting also covers input and output arrows and inline comments.

## Install

From this directory, build the VSIX with Node.js 22 or later and Python 3.11
or later.

```sh
npm ci
npm test
npm run package
code --install-extension rune-0.1.1.vsix
```

You can also choose **Extensions: Install from VSIX...** from the VS Code
Command Palette. Open the [sample REST app][rune-example] and the
[Vect interpolation example][vect-example]. The language modes are
**Vectrune** and **Vect Script**. With the [Vectrune CLI][cli] installed,
run `vectrune check examples/testing/app.rune` or
`vectrune examples/vect/interpolation.vect` from the repository root.

## Develop

`npm run build` generates the TextMate grammars from their templates and
the shared [language reference][reference]. Both editor plugin builds read
`editor_keywords` and use the reference inventory for builtin names and
aliases. Tests and packaging regenerate the grammars automatically. Set
`PYTHON` to use a specific Python executable.

After building, open the extension in a development host with
`code --extensionDevelopmentPath="$(pwd)"`.

[rune-example]: https://github.com/davethomas11/vectrune/blob/main/examples/testing/app.rune
[vect-example]: https://github.com/davethomas11/vectrune/blob/main/examples/vect/interpolation.vect
[cli]: https://github.com/davethomas11/vectrune#installation-options
[reference]: https://github.com/davethomas11/vectrune/blob/main/knowledge/reference/library.json
