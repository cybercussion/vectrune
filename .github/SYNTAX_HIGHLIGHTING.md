# Vectrune syntax highlighting

The [VS Code extension](../rune-vscode/README.md) and
[IntelliJ IDEA plugin](../intellij_plugin/README.md) highlight `.rune`
documents and `.vect` scripts. Both builds use the shared
[language reference](../knowledge/reference/library.json) for keywords and
builtins. VS Code generates its TextMate grammars from
[the templates](../rune-vscode/syntaxes/). IntelliJ IDEA also offers a
Structure view for `.rune` documents.

Repository language metadata lives in [`.gitattributes`](../.gitattributes)
and [`languages.yml`](../languages.yml). GitHub's hosted highlighting uses
its [Linguist language registry](https://github.com/github-linguist/linguist).
