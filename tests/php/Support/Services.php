<?php

declare(strict_types=1);

namespace Ocean\Tests\Support;

use PHPUnit\Framework\TestCase;

/**
 * The PostgreSQL and Redis servers a test may use. docker/test-services.sh
 * starts both and passes their URLs in OCEAN_TEST_PG and OCEAN_TEST_REDIS.
 * Without the variable a test that needs the server is skipped, with the
 * reason; with a variable that is not such a URL it fails.
 */
final class Services
{
    public const string POSTGRES = 'OCEAN_TEST_PG';

    public const string REDIS = 'OCEAN_TEST_REDIS';

    /**
     * The PostgreSQL URL, postgres://user:password@host:port/database, or
     * the test is skipped.
     */
    public static function postgres(): string
    {
        return self::url(self::POSTGRES);
    }

    /** The Redis URL, redis://host:port, or the test is skipped. */
    public static function redis(): string
    {
        return self::url(self::REDIS);
    }

    /**
     * The host and port of $url, a URL with the scheme $scheme, or
     * $defaultPort without one.
     *
     * @return array{string, int}
     *
     * @throws \InvalidArgumentException when $url is not such a URL
     */
    public static function endpoint(string $url, string $scheme, int $defaultPort): array
    {
        $parts = parse_url($url);
        if ($parts === false || ($parts['scheme'] ?? null) !== $scheme || ($parts['host'] ?? '') === '') {
            throw new \InvalidArgumentException("not a {$scheme}:// URL with a host: {$url}");
        }

        return [$parts['host'], $parts['port'] ?? $defaultPort];
    }

    private static function url(string $variable): string
    {
        $url = getenv($variable);
        if ($url === false || $url === '') {
            TestCase::markTestSkipped("{$variable} is not set: run the tests through docker/test-services.sh");
        }

        return $url;
    }
}
