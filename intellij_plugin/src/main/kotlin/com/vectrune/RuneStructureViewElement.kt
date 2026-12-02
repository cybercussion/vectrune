package com.vectrune

import com.intellij.icons.AllIcons
import com.intellij.ide.structureView.StructureViewTreeElement
import com.intellij.ide.util.treeView.smartTree.TreeElement
import com.intellij.navigation.ItemPresentation
import com.intellij.psi.NavigatablePsiElement
import com.intellij.psi.tree.TokenSet

class RuneStructureViewElement(private val element: NavigatablePsiElement) : StructureViewTreeElement {
    override fun getValue() = element
    override fun navigate(requestFocus: Boolean) = element.navigate(requestFocus)
    override fun canNavigate() = element.canNavigate()
    override fun canNavigateToSource() = element.canNavigateToSource()

    override fun getPresentation(): ItemPresentation = object : ItemPresentation {
        override fun getPresentableText() = when (element) {
            is RuneFile -> element.name
            else -> element.firstChild.text.trimEnd()
        }

        override fun getIcon(unused: Boolean) = when (element.node.elementType) {
            RuneTypes.SECTION_GROUP -> AllIcons.Nodes.Package
            RuneTypes.PROPERTY -> AllIcons.Nodes.Property
            else -> RuneFileType.INSTANCE.icon
        }
    }

    override fun getChildren(): Array<TreeElement> {
        val childTypes = when {
            element is RuneFile -> SECTIONS
            element.node.elementType == RuneTypes.SECTION_GROUP -> PROPERTIES
            else -> return emptyArray()
        }
        return element.node.getChildren(childTypes)
            .map { RuneStructureViewElement(it.psi as NavigatablePsiElement) }
            .toTypedArray()
    }

    private companion object {
        val SECTIONS = TokenSet.create(RuneTypes.SECTION_GROUP)
        val PROPERTIES = TokenSet.create(RuneTypes.PROPERTY)
    }
}
