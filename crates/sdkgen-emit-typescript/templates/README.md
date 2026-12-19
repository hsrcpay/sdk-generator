# {{ package_name }}

{{ project.description }}

## Install

```sh
bun add {{ package_name }}
```

## Quick start

```ts
{% if clients %}
import { {{ clients[0].class }} } from "{{ package_name }}";

const client = new {{ clients[0].class }}({ {{ clients[0].option }}: process.env.{{ project.api_key_env }}! });
{% endif %}
```

## Resources

| Resource | Methods |
|---|---|
{% for r in resources %}
| `{{ r.accessor }}`{% if r.children %} (+ {{ r.children | join(", ") }}){% endif %} | {% for m in r.methods %}`{{ m }}`{% if not loop.last %}, {% endif %}{% endfor %} |
{% endfor %}
