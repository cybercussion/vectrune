package com.vectrune

import com.intellij.lang.Language
import com.intellij.psi.tree.IElementType

internal open class SourceTokens(language: Language) {
    val COMMENT = IElementType("comment", language)
    val NEWLINE = IElementType("newline", language)
    val ASSIGNMENT_KEY = IElementType("assignment key", language)
    val STRING = IElementType("string", language)
    val NUMBER = IElementType("number", language)
    val KEYWORD = IElementType("keyword", language)
    val BUILTIN = IElementType("builtin", language)
    val CONSTANT = IElementType("constant", language)
    val INTERPOLATION = IElementType("interpolation", language)
    val BRACE = IElementType("brace", language)
    val BRACKET = IElementType("bracket", language)
    val COMMA = IElementType("comma", language)
    val OPERATOR = IElementType("operator", language)
    val TEXT = IElementType("text", language)
}

internal object RuneTypes : SourceTokens(RuneLanguage) {
    val SECTION = RuneTokenType("section name")
    val SECTION_PATH = RuneTokenType("section path")
    val SECTION_HEADER = RuneTokenType("section header")
    val PLACEHOLDER = RuneTokenType("config placeholder")
    val MAP_KEY = RuneTokenType("map key")
    val PROPERTY = RuneTokenType("property")
    val ROOT_ASSIGNMENT_KEY = RuneTokenType("column-zero assignment key")
    val SECTION_GROUP = RuneTokenType("section group")
}
