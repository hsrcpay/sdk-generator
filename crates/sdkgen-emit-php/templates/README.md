# {{ project.name }} PHP SDK

```bash
composer require {{ composer_name }}
```

```php
use {{ namespace }}\{{ client_class }};

$client = new {{ client_class }}(getenv({{ project.api_key_env | php }}));
```

Requires PHP 8.1+. Guzzle is the default HTTP client; pass any PSR-18 client with the `http_client` option.
