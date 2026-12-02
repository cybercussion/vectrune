package com.vectrune

import com.intellij.extapi.psi.ASTWrapperPsiElement
import com.intellij.extapi.psi.PsiFileBase
import com.intellij.lang.ASTNode
import com.intellij.lang.Language
import com.intellij.lang.ParserDefinition
import com.intellij.lang.PsiParser
import com.intellij.openapi.fileTypes.LanguageFileType
import com.intellij.lexer.Lexer
import com.intellij.openapi.project.Project
import com.intellij.psi.FileViewProvider
import com.intellij.psi.tree.IFileElementType
import com.intellij.psi.tree.TokenSet

object VectLanguage : Language("Vect")

object VectFileType : LanguageFileType(VectLanguage) {
    override fun getName() = "Vect Script"
    override fun getDescription() = "Vectrune script file"
    override fun getDefaultExtension() = "vect"
    override fun getIcon() = RuneIcons.FILE
}

internal object VectTypes : SourceTokens(VectLanguage)

class VectParserDefinition : ParserDefinition {
    override fun createLexer(project: Project?): Lexer = SourceLexer(VectTypes)
    override fun createParser(project: Project?) = PsiParser { root, builder ->
        val file = builder.mark()
        while (!builder.eof()) builder.advanceLexer()
        file.done(root)
        builder.treeBuilt
    }

    override fun getFileNodeType() = FILE
    override fun getCommentTokens() = COMMENTS
    override fun getStringLiteralElements() = STRINGS
    override fun createElement(node: ASTNode) = ASTWrapperPsiElement(node)

    override fun createFile(viewProvider: FileViewProvider) =
        object : PsiFileBase(viewProvider, VectLanguage) {
            override fun getFileType() = VectFileType
        }

    private companion object {
        val FILE = IFileElementType(VectLanguage)
        val COMMENTS = TokenSet.create(VectTypes.COMMENT)
        val STRINGS = TokenSet.create(VectTypes.STRING)
    }
}
