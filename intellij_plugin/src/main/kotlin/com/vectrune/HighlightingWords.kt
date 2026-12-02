package com.vectrune

internal object HighlightingWords {
    private val words = checkNotNull(javaClass.getResourceAsStream("/highlighting.properties")) {
        "Missing generated Vectrune highlighting inventory"
    }.bufferedReader(Charsets.UTF_8).useLines { lines ->
        lines.map { it.substringBefore('=') to it.substringAfter('=') }
            .groupBy({ it.first }, { it.second })
            .mapValues { (_, names) -> names.toSet() }
    }

    fun keywords(language: String) = words.getValue("$language.keyword")
    fun builtins(language: String) = words.getValue("$language.builtin")
}
