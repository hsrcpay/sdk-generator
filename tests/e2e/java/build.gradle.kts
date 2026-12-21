plugins {
    java
}

repositories {
    mavenCentral()
}

dependencies {
    testImplementation("com.acme:acme-java")
    testImplementation(platform("org.junit:junit-bom:5.11.4"))
    testImplementation("org.junit.jupiter:junit-jupiter")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
}

tasks.withType<JavaCompile>().configureEach {
    options.release = 17
}

tasks.test {
    useJUnitPlatform()
    environment("ACME_MOCK_URL", System.getenv("ACME_MOCK_URL") ?: "http://127.0.0.1:4010")
    environment("ACME_API_KEY", "sk_test_env")
    testLogging {
        events("failed")
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
