package com.vectrune

import com.intellij.extapi.psi.ASTWrapperPsiElement
import com.intellij.lang.ASTNode
import com.intellij.lang.ParserDefinition
import com.intellij.lang.PsiBuilder
import com.intellij.lang.PsiParser
import com.intellij.lexer.Lexer
import com.intellij.openapi.project.Project
import com.intellij.psi.FileViewProvider
import com.intellij.psi.tree.IElementType
import com.intellij.psi.tree.IFileElementType
import com.intellij.psi.tree.TokenSet

class RuneParserDefinition : ParserDefinition {
    override fun createLexer(project: Project?): Lexer = SourceLexer(RuneTypes)
    override fun createParser(project: Project?) = PsiParser(::parse)
    override fun getFileNodeType() = FILE
    override fun getCommentTokens() = COMMENTS
    override fun getStringLiteralElements() = STRINGS
    override fun createElement(node: ASTNode) = ASTWrapperPsiElement(node)
    override fun createFile(viewProvider: FileViewProvider) = RuneFile(viewProvider)

    // The PSI supplies the outline. Rune itself validates section bodies and embedded languages.
    private fun parse(root: IElementType, builder: PsiBuilder): ASTNode {
        val file = builder.mark()
        var section: PsiBuilder.Marker? = null
        while (!builder.eof()) {
            when (builder.tokenType) {
                RuneTypes.SECTION -> {
                    section?.done(RuneTypes.SECTION_GROUP)
                    section = builder.mark()
                    val header = builder.mark()
                    builder.advanceLexer()
                    if (builder.tokenType == RuneTypes.SECTION_PATH) builder.advanceLexer()
                    header.done(RuneTypes.SECTION_HEADER)
                }
                RuneTypes.ROOT_ASSIGNMENT_KEY -> {
                    val property = builder.mark()
                    while (!builder.eof() && builder.tokenType != RuneTypes.NEWLINE) {
                        builder.advanceLexer()
                    }
                    property.done(RuneTypes.PROPERTY)
                }
                else -> builder.advanceLexer()
            }
        }
        section?.done(RuneTypes.SECTION_GROUP)
        file.done(root)
        return builder.treeBuilt
    }

    private companion object {
        val FILE = IFileElementType(RuneLanguage)
        val COMMENTS = TokenSet.create(RuneTypes.COMMENT)
        val STRINGS = TokenSet.create(RuneTypes.STRING)
    }
}
