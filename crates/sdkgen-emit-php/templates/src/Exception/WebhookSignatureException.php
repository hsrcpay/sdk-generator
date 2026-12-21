{{ header }}

namespace {{ namespace }}\Exception;

/**
 * A webhook signature is missing, malformed, too old or does not match.
 */
final class WebhookSignatureException extends {{ prefix }}Exception
{
}
