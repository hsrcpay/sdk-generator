# {{ project.name }} Java SDK

Java 17+. Gradle:

```kotlin
implementation("{{ group_id }}:{{ artifact_id }}:{{ version }}")
```

```java
import {{ package }}.{{ client_class }};

{{ client_class }} client = {{ client_class }}.builder().apiKey(System.getenv({{ project.api_key_env | tojson }})).build();
```
