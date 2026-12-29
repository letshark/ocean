<?php

declare(strict_types=1);

namespace Ocean\Tests\Worker\Frame;

use Ocean\Result;
use Ocean\Worker\Frame\CancelFrame;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Frame\StopFrame;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/**
 * The byte layouts here are pinned on the Rust side too, in
 * crates/ocean-runtime/src/ipc/frame.rs.
 */
#[CoversClass(Codec::class)]
final class CodecTest extends TestCase
{
    /** The request payload of the Rust test request_frame_layout, without its length prefix. */
    private const string REQUEST_PAYLOAD = "\x01"
        . "\x00\x00\x00\x00\x00\x00\x00\x07" // request id
        . "\x00\x00\x00\x03" // route id
        . "\x00\x02" // parameter count
        . "\x01\x00\x00\x00\x03-42" // int
        . "\x02\x00\x00\x00\x03\xc3\xa9/" // string "é/"
        . "\x00\x00\x00\x04POST"
        . "\x00\x00\x00\x06/a?b=1"
        . "\x00\x00\x00\x02"
        . "\x00\x00\x00\x06accept\x00\x00\x00\x01x"
        . "\x00\x00\x00\x06accept\x00\x00\x00\x01y"
        . "\x00\x00\x00\x02\x00\xff";

    /** The response frame the Rust test response_decodes decodes, length prefix included. */
    private const string RESPONSE_FRAME = "\x00\x00\x00\x1e"
        . "\x02"
        . "\x00\x00\x00\x00\x00\x00\x00\x07"
        . "\x00\xc9"
        . "\x00\x00\x00\x01"
        . "\x00\x00\x00\x01a\x00\x00\x00\x00"
        . "\x00\x00\x00\x02ok";

    public function testDecodesARequest(): void
    {
        $message = self::valueOf(Codec::decodeRuntimeMessage(self::REQUEST_PAYLOAD));

        self::assertEquals(
            new RequestFrame(7, 3, [-42, "\xc3\xa9/"], 'POST', '/a?b=1', [['accept', 'x'], ['accept', 'y']], "\x00\xff"),
            $message,
        );
        self::assertInstanceOf(RequestFrame::class, $message);
        self::assertSame([-42, "\xc3\xa9/"], $message->params, 'an int arrives as an int');
    }

    /**
     * @return iterable<string, array{string}>
     */
    public static function invalidParameters(): iterable
    {
        yield 'int with a leading zero' => ["\x01\x00\x00\x00\x03007"];
        yield 'int with a plus' => ["\x01\x00\x00\x00\x02+7"];
        yield 'int that is text' => ["\x01\x00\x00\x00\x03abc"];
        yield 'int over 64 bits' => ["\x01\x00\x00\x00\x139223372036854775808"];
        yield 'empty int' => ["\x01\x00\x00\x00\x00"];
        yield 'unknown kind' => ["\x03\x00\x00\x00\x01x"];
    }

    #[DataProvider('invalidParameters')]
    public function testRefusesAParameterThatIsNotWhatItsKindSays(string $param): void
    {
        $payload = "\x01" . str_repeat("\x00", 7) . "\x01" . "\x00\x00\x00\x00" . "\x00\x01" . $param
            . "\x00\x00\x00\x03GET" . "\x00\x00\x00\x01/" . "\x00\x00\x00\x00" . "\x00\x00\x00\x00";

        self::assertSame(FrameError::InvalidParameter, self::errorOf(Codec::decodeRuntimeMessage($payload)));
    }

    public function testTheRequestIdComesBackUnchangedEvenAboveTheIntRange(): void
    {
        $payload = "\x01" . str_repeat("\xff", 8) . "\x00\x00\x00\x00" . "\x00\x00"
            . "\x00\x00\x00\x03GET" . "\x00\x00\x00\x01/" . "\x00\x00\x00\x00" . "\x00\x00\x00\x00";
        $request = self::valueOf(Codec::decodeRuntimeMessage($payload));
        self::assertInstanceOf(RequestFrame::class, $request);

        $frame = self::valueOf(Codec::encodeResponse($request->id, new ResponseFrame(200, [], '')));
        self::assertSame(str_repeat("\xff", 8), substr($frame, 5, 8));
    }

    public function testDecodesAStop(): void
    {
        self::assertInstanceOf(StopFrame::class, self::valueOf(Codec::decodeRuntimeMessage("\x04")));
    }

    /** The cancel payload of the Rust test cancel_frame_layout, without its length prefix. */
    public function testDecodesACancel(): void
    {
        self::assertEquals(
            new CancelFrame(7),
            self::valueOf(Codec::decodeRuntimeMessage("\x05\x00\x00\x00\x00\x00\x00\x00\x07")),
        );

        $payload = "\x05\xff\xff\xff\xff\xff\xff\xff\xfe";
        $cancel = self::valueOf(Codec::decodeRuntimeMessage($payload));
        self::assertInstanceOf(CancelFrame::class, $cancel);
        self::assertSame(
            "\x00\x00\x00\x09\x06" . substr($payload, 1),
            Codec::cancelledFrame($cancel->id),
            'an id above the int range comes back unchanged',
        );

        for ($cut = 1; $cut < \strlen($payload); $cut++) {
            self::assertSame(FrameError::Truncated, self::errorOf(Codec::decodeRuntimeMessage(substr($payload, 0, $cut))), "cut at {$cut}");
        }
        self::assertSame(FrameError::TrailingBytes, self::errorOf(Codec::decodeRuntimeMessage($payload . "\x00")));
    }

    /** The cancelled payload of the Rust test cancelled_decodes, length prefix included. */
    public function testEncodesCancelled(): void
    {
        self::assertSame("\x00\x00\x00\x09\x06\x00\x00\x00\x00\x00\x00\x00\x07", Codec::cancelledFrame(7));
        self::assertSame("\x00\x00\x00\x09\x06\xff\xff\xff\xff\xff\xff\xff\xfe", Codec::cancelledFrame(-2));
    }

    public function testRefusesEveryTruncation(): void
    {
        for ($cut = 0; $cut < \strlen(self::REQUEST_PAYLOAD); $cut++) {
            self::assertSame(
                FrameError::Truncated,
                self::errorOf(Codec::decodeRuntimeMessage(substr(self::REQUEST_PAYLOAD, 0, $cut))),
                "cut at {$cut}",
            );
        }
    }

    /**
     * @return iterable<string, array{int}>
     */
    public static function kindsAWorkerDoesNotReceive(): iterable
    {
        yield 'zero' => [0];
        yield 'response' => [2];
        yield 'ready' => [3];
        yield 'cancelled' => [6];
        yield 'unknown' => [7];
        yield 'highest' => [255];
    }

    #[DataProvider('kindsAWorkerDoesNotReceive')]
    public function testRefusesKindsAWorkerDoesNotReceive(int $kind): void
    {
        $payload = \chr($kind) . substr(self::REQUEST_PAYLOAD, 1);

        self::assertSame(FrameError::UnexpectedKind, self::errorOf(Codec::decodeRuntimeMessage($payload)));
    }

    public function testRefusesTrailingBytes(): void
    {
        self::assertSame(
            FrameError::TrailingBytes,
            self::errorOf(Codec::decodeRuntimeMessage(self::REQUEST_PAYLOAD . "\x00")),
        );
        self::assertSame(FrameError::TrailingBytes, self::errorOf(Codec::decodeRuntimeMessage("\x04\x00")));
    }

    public function testABogusHeaderCountEndsAtTheFirstMissingField(): void
    {
        $payload = "\x01" . str_repeat("\x00", 7) . "\x01" . "\x00\x00\x00\x00" . "\x00\x00"
            . "\x00\x00\x00\x03GET\x00\x00\x00\x01/\xff\xff\xff\xff";

        self::assertSame(FrameError::Truncated, self::errorOf(Codec::decodeRuntimeMessage($payload)));
    }

    public function testEncodesAResponse(): void
    {
        $frame = self::valueOf(Codec::encodeResponse(7, new ResponseFrame(201, [['a', '']], 'ok')));

        self::assertSame(self::RESPONSE_FRAME, $frame);
    }

    public function testEncodesRepeatedHeadersAndBinaryBodiesUnchanged(): void
    {
        $frame = self::valueOf(Codec::encodeResponse(
            1,
            new ResponseFrame(200, [['set-cookie', 'a=1'], ['set-cookie', "b=\xff"]], "\x00\x01"),
        ));

        self::assertSame(
            "\x00\x00\x00\x3f\x02\x00\x00\x00\x00\x00\x00\x00\x01\x00\xc8\x00\x00\x00\x02"
            . "\x00\x00\x00\x0aset-cookie\x00\x00\x00\x03a=1"
            . "\x00\x00\x00\x0aset-cookie\x00\x00\x00\x03b=\xff"
            . "\x00\x00\x00\x02\x00\x01",
            $frame,
        );
    }

    /**
     * @return iterable<string, array{int, bool}>
     */
    public static function statuses(): iterable
    {
        yield 'below 100' => [99, false];
        yield 'lowest' => [100, true];
        yield 'highest' => [599, true];
        yield 'above the range of RFC 9110' => [600, false];
        yield 'four digits' => [1000, false];
        yield 'wraps around a u16' => [65536 + 200, false];
        yield 'negative' => [-200, false];
    }

    #[DataProvider('statuses')]
    public function testAcceptsOnlyStatusesFrom100To599(int $status, bool $accepted): void
    {
        $result = Codec::encodeResponse(1, new ResponseFrame($status, [], ''));

        self::assertSame($accepted, $result->isOk());
        if (!$accepted) {
            self::assertSame(FrameError::InvalidStatus, self::errorOf($result));
        }
    }

    public function testRefusesAResponseOverTheLimit(): void
    {
        $body = str_repeat('x', Codec::MAX_PAYLOAD);

        self::assertSame(FrameError::TooLarge, self::errorOf(Codec::encodeResponse(1, new ResponseFrame(200, [], $body))));
    }

    /** The ready payload of the Rust test ready_decodes_and_checks_the_version. */
    public function testTheReadyFrameCarriesTheProtocolVersionTheBuildAndTheExtension(): void
    {
        self::assertSame(3, Codec::PROTOCOL_VERSION);
        self::assertSame(
            "\x00\x00\x00\x12\x03\x00\x03\x00\x00\x00\x02b1\x00\x00\x00\x050.2.0",
            Codec::readyFrame('b1', '0.2.0'),
        );
        self::assertSame("\x00\x00\x00\x0b\x03\x00\x03\x00\x00\x00\x00\x00\x00\x00\x00", Codec::readyFrame('', ''));
    }

    public function testReadsBigEndianU32(): void
    {
        self::assertSame(0, Codec::u32At("\x00\x00\x00\x00", 0));
        self::assertSame(0x01020304, Codec::u32At("\xff\x01\x02\x03\x04", 1));
        self::assertSame(4_294_967_295, Codec::u32At("\xff\xff\xff\xff", 0));
    }

    /**
     * @template T
     *
     * @param Result<T, FrameError> $result
     *
     * @return T
     */
    private static function valueOf(Result $result): mixed
    {
        return $result->match(
            ok: static fn (mixed $value): mixed => $value,
            err: static fn (FrameError $error): never => self::fail("expected a value, got {$error->name}"),
        );
    }

    /**
     * @param Result<mixed, FrameError> $result
     */
    private static function errorOf(Result $result): FrameError
    {
        return $result->match(
            ok: static fn (mixed $value): never => self::fail('expected an error, got a value'),
            err: static fn (FrameError $error): FrameError => $error,
        );
    }
}
