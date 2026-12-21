// {{ marker }}
// sdkgen {{ generator_version }}, {{ project.name }} API {{ project.api_version }}.

plugins {
    `java-library`
}

group = {{ group_id | tojson }}
version = {{ version | tojson }}
description = {{ ("Official Java SDK for the " ~ project.name ~ ".") | tojson }}

java {
    withSourcesJar()
    withJavadocJar()
}

repositories {
    mavenCentral()
}

dependencies {
    api("com.fasterxml.jackson.core:jackson-databind:2.18.2")
}

tasks.withType<JavaCompile>().configureEach {
    options.release = 17
    options.encoding = "UTF-8"
    options.compilerArgs.add("-Xlint:all")
}

tasks.withType<Javadoc>().configureEach {
    (options as StandardJavadocDocletOptions).addBooleanOption("Xdoclint:none", true)
}
