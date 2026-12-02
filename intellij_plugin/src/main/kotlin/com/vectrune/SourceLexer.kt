package com.vectrune

import com.intellij.lexer.LexerBase
import com.intellij.psi.TokenType
import com.intellij.psi.tree.IElementType
import java.util.regex.Pattern

internal class SourceLexer(private val tokens: SourceTokens) : LexerBase() {
    private val isVect = tokens === VectTypes
    private val language = if (isVect) "vect" else "rune"
    private val keywords = HighlightingWords.keywords(language)
    private val builtins = HighlightingWords.builtins(language)
    private var buffer: CharSequence = ""
    private var end = 0
    private var start = 0
    private var next = 0
    private var type: IElementType? = null
    private var quote = NO_QUOTE
    private var sectionPathPending = false
    private var tokenState = 0

    private val word = Pattern.compile(
        if (isVect) "[A-Za-z_][A-Za-z0-9_.]*" else "[A-Za-z_][A-Za-z0-9_./-]*"
    ).matcher("")
    private val assignment = Pattern.compile(
        if (isVect) "[A-Za-z_][A-Za-z0-9_]*(?=[ \\t]*=(?!=))"
        else "[A-Za-z_][A-Za-z0-9_.:-]*(?=[ \\t]*=(?!=))"
    ).matcher("")
    private val mapKey = Pattern.compile("[A-Za-z_][A-Za-z0-9_.-]*(?=[ \\t]+\\{[ \\t]*(?:\\r|\\n|$))").matcher("")
    private val qualifiedName = Pattern.compile("[A-Za-z_][A-Za-z0-9_.-]*").matcher("")
    private val placeholder = Pattern.compile("""%[A-Z][A-Z0-9_]*%|\$[A-Za-z_][A-Za-z0-9_]*\$""").matcher("")
    private val number = Pattern.compile("[0-9]+(?:\\.[0-9]+)?(?:[eE][+-]?[0-9]+)?").matcher("")
    private val interpolation = Pattern.compile("\\{[A-Za-z_][A-Za-z0-9_.:\\[\\]-]*}").matcher("")
    private val operator = Pattern.compile(
        if (isVect) "===|!==|==|!=|<=|>=|<-|->|&&|\\|\\||\\.\\.|[=<>+*/%&|!-]"
        else "===|!==|==|!=|<=|>=|<-|=>|\\+\\+|--|[=<>+*/&|!-]"
    ).matcher("")

    override fun start(buffer: CharSequence, startOffset: Int, endOffset: Int, initialState: Int) {
        this.buffer = buffer
        end = endOffset
        word.reset(buffer)
        assignment.reset(buffer)
        mapKey.reset(buffer)
        qualifiedName.reset(buffer)
        placeholder.reset(buffer)
        number.reset(buffer)
        interpolation.reset(buffer)
        operator.reset(buffer)
        next = startOffset
        sectionPathPending = initialState == SECTION_PATH_STATE
        quote = if (sectionPathPending) NO_QUOTE else initialState.toChar()
        advance()
    }

    override fun getState() = tokenState
    override fun getTokenType() = type
    override fun getTokenStart() = start
    override fun getTokenEnd() = next
    override fun getBufferSequence() = buffer
    override fun getBufferEnd() = end

    override fun advance() {
        start = next
        tokenState = if (sectionPathPending) SECTION_PATH_STATE else quote.code
        type = if (start == end) null else scanToken()
    }

    private fun scanToken(): IElementType {
        val character = buffer[start]
        next = start + 1
        val startsLine = start == 0 || isNewline(buffer[start - 1])
        return when {
            isNewline(character) -> {
                if (character == '\r' && next < end && buffer[next] == '\n') next++
                quote = NO_QUOTE
                sectionPathPending = false
                tokens.NEWLINE
            }
            sectionPathPending -> {
                scanLine()
                sectionPathPending = false
                RuneTypes.SECTION_PATH
            }
            quote != NO_QUOTE -> scanStringContent(start)
            isHorizontalSpace(character) -> {
                while (next < end && isHorizontalSpace(buffer[next])) next++
                TokenType.WHITE_SPACE
            }
            !isVect && character == '@' && startsLine && next < end && !isNewline(buffer[next]) -> {
                while (next < end && buffer[next] != '/' && !buffer[next].isWhitespace()) next++
                sectionPathPending = next < end && !isNewline(buffer[next])
                RuneTypes.SECTION
            }
            character == '#' && (isVect || followsOnlyIndentation()) -> {
                scanLine()
                tokens.COMMENT
            }
            character == '"' || (isVect && character == '\'') -> {
                quote = character
                scanStringContent(next)
            }
            !isVect && placeholder.region(start, end).lookingAt() -> {
                next = placeholder.end()
                RuneTypes.PLACEHOLDER
            }
            interpolation.region(start, end).lookingAt() -> {
                next = interpolation.end()
                tokens.INTERPOLATION
            }
            assignment.region(start, end).lookingAt() -> {
                next = assignment.end()
                if (!isVect && startsLine) RuneTypes.ROOT_ASSIGNMENT_KEY else tokens.ASSIGNMENT_KEY
            }
            word.region(start, end).lookingAt() -> {
                next = word.end()
                when (buffer.subSequence(start, next).toString()) {
                    in keywords -> tokens.KEYWORD
                    in CONSTANTS -> tokens.CONSTANT
                    else -> classifyName()
                }
            }
            character == '[' || character == ']' -> tokens.BRACKET
            character == '{' || character == '}' -> tokens.BRACE
            character == ',' -> tokens.COMMA
            number.region(start, end).lookingAt() -> {
                next = number.end()
                tokens.NUMBER
            }
            operator.region(start, end).lookingAt() -> {
                next = operator.end()
                tokens.OPERATOR
            }
            else -> tokens.TEXT
        }
    }

    private fun scanStringContent(contentStart: Int): IElementType {
        next = contentStart
        while (next < end && !isNewline(buffer[next])) {
            val current = buffer[next]
            val embedded = when {
                current == '{' && interpolation.region(next, end).lookingAt() -> tokens.INTERPOLATION
                !isVect && current == '%' && placeholder.region(next, end).lookingAt() -> RuneTypes.PLACEHOLDER
                else -> null
            }
            if (embedded != null) {
                if (next > start) return tokens.STRING
                next = if (embedded == tokens.INTERPOLATION) interpolation.end() else placeholder.end()
                return embedded
            }
            next++
            if (current == quote) {
                quote = NO_QUOTE
                break
            }
            if (current == '\\' && next < end && !isNewline(buffer[next])) next++
        }
        if (next == end || isNewline(buffer[next])) quote = NO_QUOTE
        return tokens.STRING
    }

    private fun classifyName(): IElementType {
        val nameEnd = if (isVect && next < end && buffer[next] == '-' &&
            qualifiedName.region(start, end).lookingAt()) qualifiedName.end() else next
        if (buffer.subSequence(start, nameEnd).toString() in builtins && isCallPosition(nameEnd)) {
            next = nameEnd
            return tokens.BUILTIN
        }
        if (!isVect && mapKey.region(start, end).lookingAt() && followsOnlyIndentation()) {
            next = mapKey.end()
            return RuneTypes.MAP_KEY
        }
        return tokens.TEXT
    }

    private fun isCallPosition(nameEnd: Int): Boolean {
        var following = nameEnd
        while (following < end && isHorizontalSpace(buffer[following])) following++
        if (following < end && buffer[following] == '(') return true

        var previous = start - 1
        while (previous >= 0 && isHorizontalSpace(buffer[previous])) previous--
        return previous < 0 || isNewline(buffer[previous]) || buffer[previous] == '='
    }

    private fun scanLine() {
        while (next < end && !isNewline(buffer[next])) next++
    }

    private fun followsOnlyIndentation(): Boolean {
        var previous = start - 1
        while (previous >= 0 && isHorizontalSpace(buffer[previous])) previous--
        return previous < 0 || isNewline(buffer[previous])
    }

    private fun isNewline(character: Char) = character == '\r' || character == '\n'

    private fun isHorizontalSpace(character: Char) = character == ' ' || character == '\t'

    private companion object {
        const val NO_QUOTE = '\u0000'
        const val SECTION_PATH_STATE = 1
        val CONSTANTS = setOf("true", "false", "null")
    }
}
