{{ header }}

namespace {{ namespace }}\Internal;

use {{ namespace }}\Exception\ValidationException;

/**
 * Checks arguments against the API contract before anything is sent.
 *
 * Types are lists: `['string']`, `['integer']`, `['number']`, `['boolean']`, `['any']`, `['literal', v]`,
 * `['array', T]`, `['map', T]`, `['model', name]`, `['enum', [values]]`, `['union', [T, ...]]`.
 *
 * @internal
 *
 * @phpstan-import-type FieldSpec from Schemas
 */
final class Validator
{
    /**
     * Throws a ValidationException listing every problem of `$value` as an instance of `$model`.
     *
     * @param array<array-key, mixed> $value
     */
    public static function validate(string $model, array $value, string $label): void
    {
        $issues = [];
        self::model($model, $value, '', $issues);
        if ($issues !== []) {
            throw new ValidationException($label, $issues);
        }
    }

    /**
     * Throws a ValidationException when `$value` is not of the type `$spec`.
     *
     * @param list<mixed> $spec
     */
    public static function check(array $spec, mixed $value, string $label): void
    {
        $issues = [];
        self::type($spec, $value, '', $issues);
        if ($issues !== []) {
            throw new ValidationException($label, $issues);
        }
    }

    /**
     * `$value` with every empty array that stands for a JSON object replaced, so it is sent as `{}` and not `[]`.
     *
     * @param list<mixed> $spec
     */
    public static function jsonValue(array $spec, mixed $value): mixed
    {
        if (!is_array($value)) {
            return $value;
        }
        switch ($spec[0]) {
            case 'array':
                return array_map(static fn (mixed $item): mixed => self::jsonValue(self::spec($spec[1]), $item), $value);
            case 'map':
                return $value === [] ? new \stdClass() : array_map(static fn (mixed $item): mixed => self::jsonValue(self::spec($spec[1]), $item), $value);
            case 'model':
                if ($value === []) {
                    return new \stdClass();
                }
                $fields = Schemas::model(is_string($spec[1]) ? $spec[1] : '')['fields'] ?? [];
                foreach ($value as $key => $item) {
                    if (isset($fields[$key])) {
                        $value[$key] = self::jsonValue($fields[$key]['type'], $item);
                    }
                }
                return $value;
            case 'union':
                foreach (is_array($spec[1]) ? $spec[1] : [] as $variant) {
                    $issues = [];
                    self::type(self::spec($variant), $value, '', $issues);
                    if ($issues === []) {
                        return self::jsonValue(self::spec($variant), $value);
                    }
                }
                return $value;
            default:
                return $value;
        }
    }

    private static function at(string $path): string
    {
        return $path === '' ? '(root)' : $path;
    }

    private static function join(string $path, string|int $key): string
    {
        return $path === '' ? (string) $key : "{$path}.{$key}";
    }

    /**
     * @param list<string> $issues
     */
    private static function model(string $name, mixed $value, string $path, array &$issues): void
    {
        $schema = Schemas::model($name);
        if ($schema === null) {
            return;
        }
        if (!is_array($value) || ($value !== [] && array_is_list($value))) {
            $issues[] = self::at($path) . ': expected an object';
            return;
        }
        $fields = $schema['fields'];
        foreach ($fields as $key => $field) {
            $here = self::join($path, $key);
            if (!array_key_exists($key, $value)) {
                if ($field['required'] ?? false) {
                    $issues[] = "{$here}: required";
                }
                continue;
            }
            $item = $value[$key];
            if ($item === null) {
                if (!($field['nullable'] ?? false)) {
                    $issues[] = "{$here}: must not be null";
                }
                continue;
            }
            self::type($field['type'], $item, $here, $issues);
            self::constraints($field, $item, $here, $issues);
        }
        if (!$schema['open']) {
            foreach (array_keys($value) as $key) {
                if (!array_key_exists($key, $fields)) {
                    $issues[] = self::join($path, $key) . ': unknown field';
                }
            }
        }
    }

    /**
     * @param list<mixed> $spec
     * @param list<string> $issues
     */
    private static function type(array $spec, mixed $value, string $path, array &$issues): void
    {
        switch ($spec[0]) {
            case 'string':
                if (!is_string($value)) {
                    $issues[] = self::at($path) . ': expected a string';
                }
                return;
            case 'integer':
                if (!is_int($value)) {
                    $issues[] = self::at($path) . ': expected an integer';
                }
                return;
            case 'number':
                if (!is_int($value) && !is_float($value)) {
                    $issues[] = self::at($path) . ': expected a number';
                }
                return;
            case 'boolean':
                if (!is_bool($value)) {
                    $issues[] = self::at($path) . ': expected a boolean';
                }
                return;
            case 'literal':
                if ($value !== $spec[1]) {
                    $issues[] = self::at($path) . ': expected ' . json_encode($spec[1]);
                }
                return;
            case 'enum':
                $values = is_array($spec[1]) ? $spec[1] : [];
                if (!in_array($value, $values, true)) {
                    $issues[] = self::at($path) . ': expected one of ' . implode(', ', array_map(static fn (mixed $v): string => is_scalar($v) ? (string) $v : '', $values));
                }
                return;
            case 'array':
                if (!is_array($value) || !array_is_list($value)) {
                    $issues[] = self::at($path) . ': expected a list';
                    return;
                }
                foreach ($value as $index => $item) {
                    self::type(self::spec($spec[1]), $item, "{$path}[{$index}]", $issues);
                }
                return;
            case 'map':
                if (!is_array($value) || ($value !== [] && array_is_list($value))) {
                    $issues[] = self::at($path) . ': expected an object';
                    return;
                }
                foreach ($value as $key => $item) {
                    self::type(self::spec($spec[1]), $item, self::join($path, $key), $issues);
                }
                return;
            case 'model':
                self::model(is_string($spec[1]) ? $spec[1] : '', $value, $path, $issues);
                return;
            case 'union':
                foreach (is_array($spec[1]) ? $spec[1] : [] as $variant) {
                    $attempt = [];
                    self::type(self::spec($variant), $value, $path, $attempt);
                    if ($attempt === []) {
                        return;
                    }
                }
                $issues[] = self::at($path) . ': matches none of the accepted shapes';
                return;
        }
    }

    /**
     * @return list<mixed>
     */
    private static function spec(mixed $spec): array
    {
        return is_array($spec) ? array_values($spec) : ['any'];
    }

    /**
     * @param FieldSpec $field
     * @param list<string> $issues
     */
    private static function constraints(array $field, mixed $value, string $path, array &$issues): void
    {
        if (is_string($value)) {
            $length = mb_strlen($value);
            if (isset($field['min_length']) && $length < $field['min_length']) {
                $issues[] = "{$path}: must have at least {$field['min_length']} characters";
            }
            if (isset($field['max_length']) && $length > $field['max_length']) {
                $issues[] = "{$path}: must have at most {$field['max_length']} characters";
            }
            if (isset($field['pattern'], $field['regex'])) {
                $regex = '/' . str_replace('/', '\/', $field['regex']) . '/u';
                // Text that is not UTF-8 makes preg_match() fail: it does not match either.
                if (@preg_match($regex, $value) !== 1) {
                    $issues[] = "{$path}: must match {$field['pattern']}";
                }
            }
        } elseif (is_int($value) || is_float($value)) {
            if (isset($field['minimum'])) {
                $low = $field['minimum'];
                $exclusive = (bool) ($field['exclusive_minimum'] ?? false);
                if ($value < $low || ($exclusive && $value == $low)) {
                    $word = $exclusive ? 'greater than' : 'at least';
                    $issues[] = "{$path}: must be {$word} " . self::number($low);
                }
            }
            if (isset($field['maximum']) && $value > $field['maximum']) {
                $issues[] = "{$path}: must be at most " . self::number($field['maximum']);
            }
        } elseif (is_array($value)) {
            $count = count($value);
            if (isset($field['min_items']) && $count < $field['min_items']) {
                $issues[] = "{$path}: must have at least {$field['min_items']} items";
            }
            if (isset($field['max_items']) && $count > $field['max_items']) {
                $issues[] = "{$path}: must have at most {$field['max_items']} items";
            }
        }
    }

    private static function number(int|float $value): string
    {
        $float = (float) $value;
        return floor($float) === $float ? (string) (int) $float : (string) $float;
    }
}
