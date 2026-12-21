{{ header }}

namespace {{ namespace }}\Exception;

/**
 * An argument breaks the API contract. Thrown before anything is sent.
 */
final class ValidationException extends {{ prefix }}Exception
{
    /**
     * @param list<string> $issues
     */
    public function __construct(public readonly string $label, public readonly array $issues)
    {
        parent::__construct('Invalid ' . $label . ': ' . implode('; ', $issues));
    }
}
