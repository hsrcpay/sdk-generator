# {{ distribution }}

{{ project.description }}

## Install

```sh
pip install {{ distribution }}
```

## Quick start

```python
from {{ module }} import {{ client_class }}

client = {{ client_class }}()  # reads {{ project.api_key_env }}
```

Every method takes `request_options={"timeout": 10, "max_retries": 0, "idempotency_key": "..."}`.
`client.<resource>.with_raw_response.<method>(...)` also returns the status, headers and request id. List calls return a
page; iterate it to walk every item of every page. `Async{{ client_class }}` has the same methods, awaitable.
