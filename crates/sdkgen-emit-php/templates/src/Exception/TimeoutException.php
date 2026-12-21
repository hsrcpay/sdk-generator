{{ header }}

namespace {{ namespace }}\Exception;

/**
 * The request took longer than the timeout.
 */
final class TimeoutException extends ConnectionException
{
}
