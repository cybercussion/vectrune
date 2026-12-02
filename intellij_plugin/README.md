# Vectrune Language Support for IntelliJ IDEA

Open `.rune` documents and `.vect` scripts with syntax highlighting and line
commenting. Use the Structure tool window to jump to sections and their
unindented assignments in `.rune` documents. Highlighting distinguishes section
names and paths, keywords and builtins, `%ROOT%` and `$NAME$` placeholders,
and array and object delimiters.

## Install

Build with JDK 21 and Python 3.11 or newer from this directory. On Windows, use `.\gradlew.bat` in place of `./gradlew`.

```sh
./gradlew test buildPlugin verifyPluginStructure
```

Open **Settings → Plugins**, choose **Install Plugin from Disk** from the gear
menu, and select `build/distributions/vectrune-intellij-0.1.2.zip`. Use the
same menu to upgrade an existing local installation. Restart the IDE if
prompted. The plugin targets IntelliJ IDEA 2025.2 through 2026.3.

Open [the sample REST app](../examples/testing/app.rune) and use **View →
Tool Windows → Structure** to jump to `@Route/GET/health`. To validate the app,
run `vectrune check examples/testing/app.rune` from the repository root with
the [Vectrune CLI](../README.md#installation-options) installed.

Open [the Vect interpolation example](../examples/vect/interpolation.vect)
to see script highlighting. Run it from the repository root in the IDE
terminal with `vectrune examples/vect/interpolation.vect`.

## Develop

`./gradlew runIde` opens a sandbox with the plugin installed. To use an
existing IntelliJ IDEA installation for a build or sandbox, pass
`-PlocalIdePath="/path/to/IntelliJ IDEA.app"` on macOS or the IDE installation
directory on Linux or Windows.

The build runs `generateHighlighting` to package the keyword and builtin lists.
Edit `editor_keywords` in the [language reference](../knowledge/reference/library.json)
to update keywords. Builtins and aliases come from the reference inventory,
which reads the native and Rune-Web command registries and the documented
names. Gradle regenerates the lists when those inputs change. To select a
specific Python executable, pass `-PpythonExecutable=/path/to/python`.
