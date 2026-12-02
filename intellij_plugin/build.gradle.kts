import org.jetbrains.intellij.platform.gradle.TestFrameworkType

plugins {
    id("org.jetbrains.intellij.platform") version "2.20.1"
    kotlin("jvm") version "2.3.10"
}

group = "com.vectrune"
version = "0.1.2"

repositories {
    mavenCentral()
    intellijPlatform {
        defaultRepositories()
    }
}

dependencies {
    intellijPlatform {
        val idePath = providers.gradleProperty("localIdePath").orNull
        if (idePath == null) {
            intellijIdeaCommunity("2025.2.6")
        } else {
            local(idePath)
        }
        testFramework(TestFrameworkType.Platform)
    }
    testImplementation("junit:junit:4.13.2")
}

kotlin {
    jvmToolchain(21)
}

intellijPlatform {
    pluginConfiguration {
        ideaVersion {
            sinceBuild = "252"
            untilBuild = "263.*"
        }
    }
}

val highlightingWords = layout.buildDirectory.file("generated/highlighting/highlighting.properties")
val generateHighlighting by tasks.registering(Exec::class) {
    val python = providers.gradleProperty("pythonExecutable").orElse(
        if (System.getProperty("os.name").startsWith("Windows")) "python" else "python3"
    )
    val generator = layout.projectDirectory.file("generate_highlighting.py")
    inputs.property("pythonExecutable", python)
    inputs.files(generator, "../knowledge/reference/library.json", "../teaching_website/reference_inventory.py", "../src/builtins.rs")
    inputs.files(fileTree("../runtime/rune-web/src/builtins") { include("*.ts") })
    outputs.file(highlightingWords)
    commandLine(python.get(), generator.asFile, highlightingWords.get().asFile)
}

tasks.processResources {
    from(rootDir.resolve("../LICENSE")) {
        into("META-INF")
    }
    from(generateHighlighting)
}
