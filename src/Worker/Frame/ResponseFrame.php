<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

/**
 * A worker's answer to a RequestFrame.
 */
final readonly class ResponseFrame
{
    /**
     * @param int                         $status  100-599 (RFC 9110); Codec::encodeResponse() refuses others
     * @param list<array{string, string}> $headers name/value pairs in order, repeats kept
     */
    public function __construct(
        public int $status,
        public array $headers,
        public string $body,
    ) {}
}
