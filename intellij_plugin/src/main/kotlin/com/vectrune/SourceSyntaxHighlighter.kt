package com.vectrune

import com.intellij.openapi.editor.DefaultLanguageHighlighterColors as Colors
import com.intellij.openapi.editor.colors.TextAttributesKey
import com.intellij.openapi.fileTypes.SyntaxHighlighterBase
import com.intellij.psi.tree.IElementType

internal class SourceSyntaxHighlighter(private val tokens: SourceTokens) : SyntaxHighlighterBase() {
    override fun getHighlightingLexer() = SourceLexer(tokens)

    override fun getTokenHighlights(tokenType: IElementType) = pack(
        when (tokenType) {
            RuneTypes.SECTION -> Colors.FUNCTION_DECLARATION
            RuneTypes.SECTION_PATH -> Colors.STRING
            RuneTypes.PLACEHOLDER -> Colors.METADATA
            RuneTypes.ROOT_ASSIGNMENT_KEY, RuneTypes.MAP_KEY, tokens.ASSIGNMENT_KEY -> Colors.INSTANCE_FIELD
            tokens.KEYWORD, tokens.CONSTANT -> Colors.KEYWORD
            tokens.BUILTIN -> Colors.PREDEFINED_SYMBOL
            tokens.STRING -> Colors.STRING
            tokens.NUMBER -> Colors.NUMBER
            tokens.COMMENT -> Colors.LINE_COMMENT
            tokens.INTERPOLATION -> Colors.MARKUP_ENTITY
            tokens.BRACE, tokens.BRACKET -> COLLECTION_DELIMITER
            tokens.COMMA -> Colors.COMMA
            tokens.OPERATOR -> Colors.OPERATION_SIGN
            else -> null
        }
    )

    private companion object {
        val COLLECTION_DELIMITER = TextAttributesKey.createTextAttributesKey(
            "VECTRUNE_COLLECTION_DELIMITER", Colors.CONSTANT
        )
    }
}
