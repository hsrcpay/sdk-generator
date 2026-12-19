{{ header }}
export const KeyKind = {
{% for k in keys %}
  {{ k.const }}: "{{ k.name }}",
{% endfor %}
} as const;
export type KeyKind = (typeof KeyKind)[keyof typeof KeyKind];

/** The API recognises a key by its prefix appearing within its first {{ auth.prefix_window }} characters. */
const PREFIX_WINDOW = {{ auth.prefix_window }};

/** Kind of a key{% for k in keys %}{% if loop.first %}: {% else %}, {% endif %}`{{ k.prefixes | join("`/`") }}...` is {{ k.name }}{% endfor %}. */
export function detectKeyKind(apiKey: string): KeyKind | undefined {
  const head = apiKey.slice(0, PREFIX_WINDOW);
{% for k in keys %}
  if ({% for p in k.prefixes %}{% if not loop.first %} || {% endif %}head.includes({{ p | tojson }}){% endfor %}) return KeyKind.{{ k.const }};
{% endfor %}
  return undefined;
}
{% if auth.test_marker %}

/** Sandbox keys carry `{{ auth.test_marker }}`; the API resolves the sandbox from the key itself. */
export const isTestKey = (apiKey: string): boolean => apiKey.includes({{ auth.test_marker | tojson }});
{% endif %}

/** True in a browser, web worker-less window context. */
export const isBrowserLike = (): boolean => {
  const scope = globalThis as { window?: { document?: unknown } };
  return typeof scope.window !== "undefined" && typeof scope.window.document !== "undefined";
};
