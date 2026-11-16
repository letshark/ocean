<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

/**
 * A request as the runtime sent it. Every field is raw bytes: header values
 * need not be UTF-8, and the body may be binary.
 */
final readonly class RequestFrame
{
    /**
     * @param string                     $target  path and query, as received
     * @param list<array{string, string}> $headers name/value pairs in order, repeats kept
     */
    public function __construct(
        public string $method,
        public string $target,
        public array $headers,
        public string $body,
    ) {}
}
