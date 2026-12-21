{{ header }}

namespace {{ namespace }}\Exception;

/**
 * The request did not get an answer: DNS, connection, TLS or a dropped connection.
 */
class ConnectionException extends {{ prefix }}Exception
{
}
