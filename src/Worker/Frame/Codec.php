<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

use Ocean\Result;

/**
 * Encodes and decodes the frames a worker exchanges with the runtime
 * (ADR-0015). The layout is documented, and pinned byte for byte, on the
 * Rust side in crates/ocean-runtime/src/ipc/frame.rs: a big-endian u32
 * payload length, then a one-byte kind and fields; a byte field is a u32
 * length and the raw bytes.
 */
final readonly class Codec
{
    /** The protocol version this worker speaks, announced in the ready frame. */
    public const int PROTOCOL_VERSION = 3;

    /** Largest accepted payload, the same limit as the runtime's. */
    public const int MAX_PAYLOAD = 16 * 1024 * 1024;

    private const int KIND_REQUEST = 1;
    private const int KIND_RESPONSE = 2;
    private const int KIND_READY = 3;
    private const int KIND_STOP = 4;
    private const int KIND_CANCEL = 5;
    private const int KIND_CANCELLED = 6;

    private const int PARAM_INT = 1;
    private const int PARAM_STRING = 2;

    /**
     * Decodes a payload (without the length prefix) sent by the runtime.
     *
     * @return Result<RequestFrame|StopFrame|CancelFrame, FrameError>
     */
    public static function decodeRuntimeMessage(string $payload): Result
    {
        $offset = 0;
        $kind = self::takeU8($payload, $offset);

        $message = match ($kind) {
            null => FrameError::Truncated,
            self::KIND_REQUEST => self::takeRequest($payload, $offset),
            self::KIND_STOP => new StopFrame(),
            self::KIND_CANCEL => self::takeCancel($payload, $offset),
            default => FrameError::UnexpectedKind,
        };
        if ($message instanceof FrameError) {
            return Result::err($message);
        }
        if ($offset !== \strlen($payload)) {
            return Result::err(FrameError::TrailingBytes);
        }

        return Result::ok($message);
    }

    /**
     * Encodes the response to request $requestId (RequestFrame::$id) as a
     * complete frame, length prefix included, so it goes out with a single
     * write.
     *
     * @return Result<string, FrameError>
     */
    public static function encodeResponse(int $requestId, ResponseFrame $response): Result
    {
        if ($response->status < 100 || $response->status > 599) {
            return Result::err(FrameError::InvalidStatus);
        }

        $parts = [pack('CJnN', self::KIND_RESPONSE, $requestId, $response->status, \count($response->headers))];
        foreach ($response->headers as [$name, $value]) {
            $parts[] = pack('N', \strlen($name)) . $name . pack('N', \strlen($value)) . $value;
        }
        $parts[] = pack('N', \strlen($response->body)) . $response->body;
        $payload = implode('', $parts);
        if (\strlen($payload) > self::MAX_PAYLOAD) {
            return Result::err(FrameError::TooLarge);
        }

        return Result::ok(pack('N', \strlen($payload)) . $payload);
    }

    /**
     * The frame a worker sends once, after it booted and before the first
     * request: the protocol version, the id of the artifact build the
     * worker loaded, and the version of the ocean extension it runs on
     * (phpversion('ocean')). The runtime compares the build with the one it
     * serves, and the extension's version with its own.
     */
    public static function readyFrame(string $build, string $extension): string
    {
        $payload = pack('CnN', self::KIND_READY, self::PROTOCOL_VERSION, \strlen($build)) . $build
            . pack('N', \strlen($extension)) . $extension;

        return pack('N', \strlen($payload)) . $payload;
    }

    /**
     * The frame that tells the runtime the worker ended request $requestId
     * (CancelFrame::$id) and sends no response for it.
     */
    public static function cancelledFrame(int $requestId): string
    {
        return pack('NCJ', 9, self::KIND_CANCELLED, $requestId);
    }

    /**
     * The big-endian u32 at $offset of $bytes, which must hold four bytes
     * there.
     */
    public static function u32At(string $bytes, int $offset): int
    {
        return (\ord($bytes[$offset]) << 24)
            | (\ord($bytes[$offset + 1]) << 16)
            | (\ord($bytes[$offset + 2]) << 8)
            | \ord($bytes[$offset + 3]);
    }

    private static function takeRequest(string $payload, int &$offset): RequestFrame|FrameError
    {
        $id = self::takeU64($payload, $offset);
        $route = self::takeU32($payload, $offset);
        $paramCount = self::takeU16($payload, $offset);
        if ($id === null || $route === null || $paramCount === null) {
            return FrameError::Truncated;
        }
        $params = [];
        for ($i = 0; $i < $paramCount; $i++) {
            $param = self::takeParam($payload, $offset);
            if ($param instanceof FrameError) {
                return $param;
            }
            $params[] = $param;
        }

        $method = self::takeField($payload, $offset);
        $target = self::takeField($payload, $offset);
        $count = self::takeU32($payload, $offset);
        if ($method === null || $target === null || $count === null) {
            return FrameError::Truncated;
        }

        // A bogus count ends at the first missing field: every pair needs at
        // least eight bytes.
        $headers = [];
        for ($i = 0; $i < $count; $i++) {
            $name = self::takeField($payload, $offset);
            $value = self::takeField($payload, $offset);
            if ($name === null || $value === null) {
                return FrameError::Truncated;
            }
            $headers[] = [$name, $value];
        }

        $body = self::takeField($payload, $offset);
        if ($body === null) {
            return FrameError::Truncated;
        }

        return new RequestFrame($id, $route, $params, $method, $target, $headers, $body);
    }

    private static function takeCancel(string $payload, int &$offset): CancelFrame|FrameError
    {
        $id = self::takeU64($payload, $offset);

        return $id === null ? FrameError::Truncated : new CancelFrame($id);
    }

    /**
     * One route parameter: a kind byte and a byte field. An int travels as
     * its canonical decimal text, which the runtime checked fits 64 bits;
     * anything else under that kind is refused rather than cast to 0.
     */
    private static function takeParam(string $payload, int &$offset): int|string|FrameError
    {
        $kind = self::takeU8($payload, $offset);
        $value = self::takeField($payload, $offset);
        if ($kind === null || $value === null) {
            return FrameError::Truncated;
        }

        return match ($kind) {
            self::PARAM_STRING => $value,
            self::PARAM_INT => (string) (int) $value === $value ? (int) $value : FrameError::InvalidParameter,
            default => FrameError::InvalidParameter,
        };
    }

    /** null when the payload ends inside the integer. */
    private static function takeU16(string $payload, int &$offset): ?int
    {
        if ($offset + 2 > \strlen($payload)) {
            return null;
        }
        $value = (\ord($payload[$offset]) << 8) | \ord($payload[$offset + 1]);
        $offset += 2;

        return $value;
    }

    /**
     * null when the payload ends inside the integer. A value above
     * PHP_INT_MAX reads as negative, which only matters for an id that
     * goes back to the runtime unchanged.
     */
    private static function takeU64(string $payload, int &$offset): ?int
    {
        if ($offset + 8 > \strlen($payload)) {
            return null;
        }
        $high = self::u32At($payload, $offset);
        $low = self::u32At($payload, $offset + 4);
        $offset += 8;

        return ($high << 32) | $low;
    }

    /** null when the payload ends before the byte. */
    private static function takeU8(string $payload, int &$offset): ?int
    {
        if ($offset + 1 > \strlen($payload)) {
            return null;
        }

        return \ord($payload[$offset++]);
    }

    /** null when the payload ends inside the integer. */
    private static function takeU32(string $payload, int &$offset): ?int
    {
        if ($offset + 4 > \strlen($payload)) {
            return null;
        }
        $value = self::u32At($payload, $offset);
        $offset += 4;

        return $value;
    }

    /** null when the payload ends inside the field. */
    private static function takeField(string $payload, int &$offset): ?string
    {
        $length = self::takeU32($payload, $offset);
        if ($length === null || $offset + $length > \strlen($payload)) {
            return null;
        }
        $field = substr($payload, $offset, $length);
        $offset += $length;

        return $field;
    }
}
