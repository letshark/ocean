<?php

declare(strict_types=1);

namespace Ocean\Tests\Support;

use PHPUnit\Framework\Attributes\CoversNothing;
use PHPUnit\Framework\TestCase;

/**
 * The servers docker/test-services.sh starts answer at the URLs it passes,
 * each in its own protocol, without a client library: the drivers' tests
 * (v0.2 steps 16 to 18) can rely on them. Skipped without the variables.
 */
#[CoversNothing]
final class ServicesTest extends TestCase
{
    public function testAnEndpointIsReadFromItsUrl(): void
    {
        self::assertSame(['postgres', 5432], Services::endpoint('postgres://ocean:secret@postgres:5432/ocean', 'postgres', 5432));
        self::assertSame(['db', 6000], Services::endpoint('postgres://ocean@db:6000/app', 'postgres', 5432));
        self::assertSame(['redis', 6379], Services::endpoint('redis://redis', 'redis', 6379));
    }

    public function testAnotherSchemeOrNoHostIsRefused(): void
    {
        foreach (['redis://redis:6379', 'postgres:///ocean', 'postgres', ''] as $url) {
            try {
                Services::endpoint($url, 'postgres', 5432);
                self::fail("accepted {$url}");
            } catch (\InvalidArgumentException $error) {
                self::assertSame("not a postgres:// URL with a host: {$url}", $error->getMessage());
            }
        }
    }

    /**
     * PostgreSQL's SSLRequest: eight bytes (length 8, code 80877103). The
     * server answers with one byte, N without TLS and S with it, and no
     * other server speaks this.
     */
    public function testPostgresAnswersAtItsUrl(): void
    {
        $url = Services::postgres();
        $socket = self::connect(Services::endpoint($url, 'postgres', 5432));
        fwrite($socket, pack('NN', 8, 80877103));

        self::assertContains(fread($socket, 1), ['N', 'S'], "no PostgreSQL answer to SSLRequest at {$url}");
        fclose($socket);
    }

    public function testRedisAnswersPing(): void
    {
        $url = Services::redis();
        $socket = self::connect(Services::endpoint($url, 'redis', 6379));
        fwrite($socket, "*1\r\n\$4\r\nPING\r\n");

        self::assertSame("+PONG\r\n", fgets($socket), "no Redis answer to PING at {$url}");
        fclose($socket);
    }

    /**
     * @param array{string, int} $endpoint
     *
     * @return resource
     */
    private static function connect(array $endpoint): mixed
    {
        [$host, $port] = $endpoint;
        $socket = @stream_socket_client("tcp://{$host}:{$port}", $code, $message, 5.0);
        if ($socket === false) {
            self::fail("cannot connect to {$host}:{$port}: {$message} ({$code})");
        }
        stream_set_timeout($socket, 5);

        return $socket;
    }
}
