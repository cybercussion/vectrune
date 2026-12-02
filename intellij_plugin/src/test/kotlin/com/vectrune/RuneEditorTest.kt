package com.vectrune

import com.intellij.ide.structureView.StructureViewTreeElement
import com.intellij.ide.structureView.TreeBasedStructureViewBuilder
import com.intellij.lang.LanguageCommenters
import com.intellij.lang.LanguageStructureViewBuilder
import com.intellij.openapi.fileTypes.SyntaxHighlighterFactory
import com.intellij.openapi.util.Disposer
import com.intellij.psi.PsiErrorElement
import com.intellij.psi.util.PsiTreeUtil
import com.intellij.testFramework.fixtures.BasePlatformTestCase

class RuneEditorTest : BasePlatformTestCase() {
    fun testFileTypeAndOutlineForMixedRuneContent() {
        val file = myFixture.configureByText(
            "example.rune",
            """
            #!RUNE
            import "parts.rune"

            @App
            name = Editor example
            type= REST

            @Route/GET/items/{id}
            run:
                validate body #Item
                if body.id != null:
                    message = "Item: {body.id}"
                    respond 200 message

            @Page/home
            view:
                <main>{message}</main>
            """.trimIndent()
        )

        assertSame(RuneFileType.INSTANCE, file.fileType)
        assertNull(PsiTreeUtil.findChildOfType(file, PsiErrorElement::class.java))
        assertEquals("#", LanguageCommenters.INSTANCE.forLanguage(file.language)?.lineCommentPrefix)
        val builder = LanguageStructureViewBuilder.getInstance().getStructureViewBuilder(file)
            as TreeBasedStructureViewBuilder
        val model = builder.createStructureViewModel(myFixture.editor)
        Disposer.register(testRootDisposable, model)
        val root = model.root
        val sections = root.children.filterIsInstance<StructureViewTreeElement>()
        assertEquals(
            listOf("@App", "@Route/GET/items/{id}", "@Page/home"),
            sections.map { it.presentation.presentableText }
        )
        val properties = sections.first().children.filterIsInstance<StructureViewTreeElement>()
        assertEquals(listOf("name", "type"), properties.map { it.presentation.presentableText })
        assertTrue(sections[1].children.isEmpty())
    }

    fun testLexerRestartsAndHighlightsRuneTokens() {
        val fileType = RuneFileType.INSTANCE
        val highlighter = checkNotNull(SyntaxHighlighterFactory.getSyntaxHighlighter(fileType, project, null))
        val input = "# note\r\n@Route/GET/items\r\nrun:\r\n    respond 200 \"OK\" {item.id}"
        val lexer = highlighter.highlightingLexer
        lexer.start(input)
        val tokens = mutableListOf<Triple<Int, Int, String>>()
        while (lexer.tokenType != null) {
            if (highlighter.getTokenHighlights(lexer.tokenType!!).isNotEmpty()) {
                tokens += Triple(lexer.tokenStart, lexer.state, lexer.tokenText)
            }
            lexer.advance()
        }
        assertEquals(
            listOf("# note", "@Route", "/GET/items", "run", "respond", "200", "\"OK\"", "{item.id}"),
            tokens.map { it.third }
        )
        for ((offset, state, token) in tokens) {
            lexer.start(input, offset, input.length, state)
            assertEquals(token, lexer.tokenText)
        }
    }

    fun testRuneReferenceWordsPlaceholdersAndCollections() {
        val input = """
            @Schema/User
            @Authentication/JWTAuth
            secret = ${'$'}jwt_secret${'$'}
            token_credentials {
                username = ${'$'}user${'$'}
            }
            @Frontend
            path = "%ROOT%"
            labels = ["{label}", {"x": 1}]
            @Route/GET /Skaters
            run:
                skaters = load-rune skateboarders.rune
                set-memory skaters skaters
                return skaters as xml
            @Logic
            action tick():
                start-timer 500 then tick
        """.trimIndent()
        val highlighter = checkNotNull(SyntaxHighlighterFactory.getSyntaxHighlighter(RuneFileType.INSTANCE, project, null))
        val lexer = highlighter.highlightingLexer
        val expected = mapOf(
            "@Schema" to RuneTypes.SECTION, "/User" to RuneTypes.SECTION_PATH,
            "/GET /Skaters" to RuneTypes.SECTION_PATH,
            "${'$'}jwt_secret${'$'}" to RuneTypes.PLACEHOLDER, "%ROOT%" to RuneTypes.PLACEHOLDER,
            "token_credentials" to RuneTypes.MAP_KEY, "[" to RuneTypes.BRACKET, "]" to RuneTypes.BRACKET,
            "{" to RuneTypes.BRACE, "}" to RuneTypes.BRACE, "," to RuneTypes.COMMA,
            "{label}" to RuneTypes.INTERPOLATION,
            "run" to RuneTypes.KEYWORD, "action" to RuneTypes.KEYWORD, "as" to RuneTypes.KEYWORD,
            "load-rune" to RuneTypes.BUILTIN, "set-memory" to RuneTypes.BUILTIN, "start-timer" to RuneTypes.BUILTIN
        )
        val found = mutableSetOf<String>()
        lexer.start(input)
        while (lexer.tokenType != null) {
            val text = lexer.tokenText
            expected[text]?.let { tokenType ->
                assertSame(text, tokenType, lexer.tokenType)
                assertTrue(highlighter.getTokenHighlights(tokenType).isNotEmpty())
                found += text
            }
            lexer.advance()
        }
        assertEquals(expected.keys, found)
        assertFalse(
            highlighter.getTokenHighlights(RuneTypes.SECTION)
                .contentEquals(highlighter.getTokenHighlights(RuneTypes.SECTION_PATH))
        )
    }

    fun testVectFileTypeAndScriptHighlighting() {
        val file = myFixture.configureByText(
            "example.vect",
            """
            #!VECT
            name <- stdio
            set attempts = 2
            while attempts > 0:
                stdio -> "Hi #{name}!" # follow-up
                .. "Try again"
                set attempts = attempts-1
                parse-json body as parsed
                record = db.request("local.rune", "main", packet)
            """.trimIndent()
        )
        assertSame(VectFileType, file.fileType)
        assertSame(VectLanguage, file.language)
        assertNotNull(file.fileType.icon)
        assertNull(PsiTreeUtil.findChildOfType(file, PsiErrorElement::class.java))
        assertEquals("#", LanguageCommenters.INSTANCE.forLanguage(file.language)?.lineCommentPrefix)

        val highlighter = checkNotNull(SyntaxHighlighterFactory.getSyntaxHighlighter(file.fileType, project, null))
        val input = file.text
        val lexer = highlighter.highlightingLexer
        val expected = mapOf(
            "#!VECT" to VectTypes.COMMENT, "<-" to VectTypes.OPERATOR, "stdio" to VectTypes.KEYWORD,
            "set" to VectTypes.KEYWORD, "2" to VectTypes.NUMBER, "while" to VectTypes.KEYWORD,
            "->" to VectTypes.OPERATOR, "\"Hi #" to VectTypes.STRING, "{name}" to VectTypes.INTERPOLATION,
            "!\"" to VectTypes.STRING, "# follow-up" to VectTypes.COMMENT, ".." to VectTypes.OPERATOR,
            "-" to VectTypes.OPERATOR, "parse-json" to VectTypes.BUILTIN, "db.request" to VectTypes.BUILTIN
        )
        val found = mutableSetOf<String>()
        val restartStates = mutableListOf<Triple<Int, Int, String>>()
        lexer.start(input)
        while (lexer.tokenType != null) {
            val text = lexer.tokenText
            val tokenType = expected[text]
            if (tokenType != null) {
                assertSame(text, tokenType, lexer.tokenType)
                assertTrue(highlighter.getTokenHighlights(tokenType).isNotEmpty())
                found += text
                restartStates += Triple(lexer.tokenStart, lexer.state, text)
            }
            lexer.advance()
        }
        assertEquals(expected.keys, found)
        for ((offset, state, text) in restartStates) {
            lexer.start(input, offset, input.length, state)
            assertEquals(text, lexer.tokenText)
            assertSame(expected[text], lexer.tokenType)
        }
    }
}
