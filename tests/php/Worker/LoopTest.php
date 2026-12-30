<?php

declare(strict_types=1);

namespace Ocean\Tests\Worker;

use Ocean\Async\Async;
use Ocean\Async\AsyncError;
use Ocean\Result;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameChannel;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Loop;
use Ocean\Worker\RequestHandler;
use Ocean\Worker\Serving;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\Attributes\RequiresFunction;
use PHPUnit\Framework\Attributes\RequiresPhpExtension;
use PHPUnit\Framework\TestCase;

/**
 * The worker loop on a socket pair of the extension's probes build: the
 * loop's channel is opened on one end, and the test plays the runtime on
 * the other. The test writes every frame the runtime sends before the loop
 * runs, then reads what the loop wrote once it returned. Times are
 * generous: they tell concurrent from sequential.
 */
#[CoversClass(Loop::class)]
#[CoversClass(Serving::class)]
#[CoversClass(FrameChannel::class)]
#[RequiresPhpExtension('ocean')]
#[RequiresFunction('ocean_probe_socket_pair')]
final class LoopTest extends TestCase
{
    private const string STOP = "\x00\x00\x00\x01\x04";

    public function testSendsReadyThenAnswersEachRequestUntilTheStopFrame(): void
    {
        $seen = [];
        $run = self::runLoop(
            self::request(1, 'GET', '/a') . self::request(2, 'POST', '/b', 'body') . self::STOP . self::request(3, 'GET', '/never'),
            self::handler(static function (RequestFrame $request) use (&$seen): ResponseFrame {
                $seen[] = $request->target;

                return new ResponseFrame(200, [['x-target', $request->target]], "{$request->method} {$request->body}");
            }),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(Codec::readyFrame('b1', 'e1'), self::frame($run, 0));
        self::assertSame(
            [[200, [['x-target', '/a']], 'GET '], [200, [['x-target', '/b']], 'POST body']],
            array_map(self::decodeResponse(...), \array_slice($run['frames'], 1)),
        );
        self::assertSame([1, 2], array_map(self::idOf(...), \array_slice($run['frames'], 1)), 'each response carries its request id');
        self::assertSame(['/a', '/b'], $seen, 'nothing is read after the stop frame');
        self::assertSame('', $run['log']);
    }

    public function testServesRequestsConcurrentlyAndWritesEachResponseWhenItIsReady(): void
    {
        $run = self::runLoop(
            self::request(1, 'GET', '/sleep/300') . self::request(2, 'GET', '/sleep/10') . self::request(3, 'GET', '/sleep/150') . self::STOP,
            self::sleeping(),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(['2 200 /sleep/10', '3 200 /sleep/150', '1 200 /sleep/300'], self::described($run));
        self::assertGreaterThanOrEqual(299.0, $run['ms']);
        self::assertLessThan(300.0 + 10.0 + 150.0, $run['ms'], 'the requests overlap');
    }

    public function testAHundredRequestsInFlightTakeAboutOneRequestsTime(): void
    {
        $input = '';
        $expected = [];
        for ($id = 1; $id <= 100; $id++) {
            $input .= self::request($id, 'GET', '/sleep/200');
            $expected[] = "{$id} 200 /sleep/200";
        }

        $run = self::runLoop($input . self::STOP, self::sleeping());

        self::assertTrue($run['result']->isOk());
        $described = self::described($run);
        sort($described);
        sort($expected);
        self::assertSame($expected, $described);
        self::assertLessThan(2_000.0, $run['ms'], 'one after another, they would take 20 s');
    }

    public function testEachRequestHasItsOwnRequestScopedServicesWhileOthersWait(): void
    {
        $input = '';
        for ($id = 1; $id <= 20; $id++) {
            $input .= self::request($id, 'GET', "/{$id}");
        }
        $handler = self::handler(static function (RequestFrame $request): ResponseFrame {
            // As the generated container builds a #[RequestScoped] service:
            // in the request's handle(), from the request.
            $service = new readonly class($request->target) {
                public function __construct(public string $target) {}
            };
            // Later requests wait less, so they run past earlier ones.
            $slept = Async::sleep((20 - (int) substr($request->target, 1)) * 5);

            return new ResponseFrame($slept->isOk() ? 200 : 503, [], $service->target);
        });

        $run = self::runLoop($input . self::STOP, $handler);

        self::assertTrue($run['result']->isOk());
        $bodies = [];
        foreach (\array_slice($run['frames'], 1) as $frame) {
            $bodies[self::idOf($frame)] = self::decodeResponse($frame);
        }
        ksort($bodies);
        self::assertSame(array_map(static fn (int $id): array => [200, [], "/{$id}"], range(1, 20)), array_values($bodies));
        self::assertSame(range(1, 20), array_keys($bodies));
    }

    public function testACancelEndsItsRequestsScopeOnlyAndIsAnsweredWithCancelled(): void
    {
        $slept = [];
        $run = self::runLoop(
            self::request(1, 'GET', '/sleep/5000') . self::request(2, 'GET', '/sleep/100') . self::cancel(1) . self::STOP,
            self::sleeping($slept),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(Codec::cancelledFrame(1), self::frame($run, 1), 'cancelled, not the response the request still returned');
        self::assertSame(['1 cancelled', '2 200 /sleep/100'], self::described($run));
        self::assertEquals(['/sleep/100' => Result::ok(null), '/sleep/5000' => Result::err(AsyncError::Cancelled)], self::sorted($slept));
        self::assertLessThan(1_000.0, $run['ms'], 'the cancelled sleep does not run on');
        self::assertSame('', $run['log']);
    }

    public function testIgnoresACancelForARequestItAlreadyAnsweredOrNeverHad(): void
    {
        $run = self::runLoop(
            self::request(1, 'GET', '/a') . self::cancel(1) . self::cancel(99) . self::request(2, 'GET', '/b') . self::STOP,
            self::handler(static fn (RequestFrame $request): ResponseFrame => new ResponseFrame(200, [], $request->target)),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(['1 200 /a', '2 200 /b'], self::described($run));
        self::assertSame('', $run['log']);
    }

    public function testTheStopFrameLetsTheRequestsInFlightFinish(): void
    {
        $run = self::runLoop(
            self::request(1, 'GET', '/sleep/200') . self::request(2, 'GET', '/sleep/50') . self::STOP . self::request(3, 'GET', '/sleep/0'),
            self::sleeping(),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(['2 200 /sleep/50', '1 200 /sleep/200'], self::described($run));
        self::assertGreaterThanOrEqual(199.0, $run['ms']);
    }

    public function testTheEndOfTheInputLetsTheRequestsInFlightFinish(): void
    {
        $run = self::runLoop(self::request(1, 'GET', '/sleep/100'), self::sleeping(), 'half-closed');

        self::assertTrue($run['result']->isOk());
        self::assertSame(['1 200 /sleep/100'], self::described($run));
    }

    public function testAnExceptionCostsOneRequestNotTheOthers(): void
    {
        $run = self::runLoop(
            self::request(5, 'GET', '/throw/50') . self::request(6, 'GET', '/sleep/150') . self::request(7, 'GET', '/sleep/0') . self::STOP,
            self::sleeping(),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(['7 200 /sleep/0', "5 500 Internal Server Error\n", '6 200 /sleep/150'], self::described($run));
        self::assertSame(
            [500, [['content-type', 'text/plain; charset=utf-8']], "Internal Server Error\n"],
            self::decodeResponse(self::frame($run, 2)),
        );
        self::assertStringContainsString('ocean-worker: uncaught RuntimeException: boom after Ok in ', $run['log']);
        self::assertStringContainsString('answering GET /throw/50 with 500', $run['log']);
    }

    public function testAnExceptionInACancelledRequestIsLoggedAndTheRequestAnsweredCancelled(): void
    {
        $run = self::runLoop(self::request(4, 'GET', '/throw/5000') . self::cancel(4) . self::STOP, self::sleeping());

        self::assertTrue($run['result']->isOk());
        self::assertSame(['4 cancelled'], self::described($run));
        self::assertStringContainsString('ocean-worker: uncaught RuntimeException: boom after Cancelled in ', $run['log']);
        self::assertStringContainsString('in GET /throw/5000, which was cancelled', $run['log']);
    }

    public function testAResponseThatCannotBeSentBecomesA500(): void
    {
        $run = self::runLoop(
            self::request(9, 'GET', '/bad') . self::STOP,
            self::handler(static fn (): ResponseFrame => new ResponseFrame(42, [], 'no')),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(["9 500 Internal Server Error\n"], self::described($run));
        self::assertStringContainsString('the response to GET /bad cannot be sent (InvalidStatus)', $run['log']);
    }

    public function testABrokenChannelEndsTheLoopWithAnError(): void
    {
        $answering = self::handler(static fn (): ResponseFrame => new ResponseFrame(200, [], ''));

        $unknownKind = self::runLoop("\x00\x00\x00\x01\x09", $answering);
        self::assertSame(FrameError::UnexpectedKind, self::errorOf($unknownKind['result']));

        $cutShort = self::runLoop("\x00\x00\x00\x09\x01", $answering, 'half-closed');
        self::assertSame(FrameError::StreamEnded, self::errorOf($cutShort['result']));

        $tooLarge = self::runLoop(pack('N', Codec::MAX_PAYLOAD + 1), $answering);
        self::assertSame(FrameError::TooLarge, self::errorOf($tooLarge['result']));
    }

    public function testABrokenChannelCancelsTheRequestsInFlightAndWritesNothingMore(): void
    {
        $slept = [];
        $run = self::runLoop(self::request(1, 'GET', '/sleep/5000') . "\x00\x00\x00\x01\x09", self::sleeping($slept));

        self::assertSame(FrameError::UnexpectedKind, self::errorOf($run['result']));
        self::assertCount(1, $run['frames'], 'the ready frame only: no response, no cancelled');
        self::assertEquals(['/sleep/5000' => Result::err(AsyncError::Cancelled)], $slept);
        self::assertLessThan(1_000.0, $run['ms']);
    }

    public function testAResponseThatCannotBeWrittenEndsTheLoopAndCancelsTheReadAndTheOtherRequests(): void
    {
        $slept = [];
        $run = self::runLoop(
            self::request(1, 'GET', '/sleep/5000') . self::request(2, 'GET', '/stop-reading'),
            static function (\Closure $stopReading) use (&$slept): RequestHandler {
                return self::sleeping($slept, $stopReading);
            },
        );

        // The runtime's end still writes, so only cancelling the loop's
        // read ends it.
        self::assertSame(FrameError::WriteFailed, self::errorOf($run['result']));
        self::assertEquals(['/sleep/5000' => Result::err(AsyncError::Cancelled)], $slept);
        self::assertLessThan(1_000.0, $run['ms'], 'the other request does not run on');
    }

    public function testAnOutputThatCannotBeWrittenEndsTheLoopBeforeAnyRequest(): void
    {
        $called = false;
        $run = self::runLoop(self::request(1, 'GET', '/'), self::handler(static function () use (&$called): ResponseFrame {
            $called = true;

            return new ResponseFrame(200, [], '');
        }), 'closed');

        self::assertSame(FrameError::WriteFailed, self::errorOf($run['result']));
        self::assertFalse($called, 'no request is read before the ready frame is sent');
    }

    /**
     * Runs a loop with $handler, on a channel whose runtime end has sent
     * $input and then is left open, half-closed (it sends nothing more,
     * and still reads) or closed. $handler may be a function of a closure
     * that makes the runtime's end stop reading, which fails the loop's
     * next write.
     *
     * @param RequestHandler|\Closure(\Closure(): void): RequestHandler $handler
     * @param 'open'|'half-closed'|'closed'                             $runtimeEnd
     *
     * @return array{result: Result<null, FrameError|AsyncError>, frames: list<string>, log: string, ms: float}
     */
    private static function runLoop(string $input, RequestHandler|\Closure $handler, string $runtimeEnd = 'open'): array
    {
        [$ours, $theirs] = ocean_probe_socket_pair();
        $channel = FrameChannel::open($ours, $ours);
        self::assertTrue(ocean_probe_close($ours));
        $peer = fopen("php://fd/{$theirs}", 'r+b');
        self::assertIsResource($peer);
        $closed = false;
        $closePeer = static function () use ($peer, $theirs, &$closed): void {
            if (!$closed) {
                $closed = true;
                fclose($peer);
                ocean_probe_close($theirs);
            }
        };

        try {
            self::assertSame(\strlen($input), fwrite($peer, $input));
            if ($runtimeEnd === 'half-closed') {
                self::assertTrue(ocean_probe_shutdown($theirs, 'write'));
            } elseif ($runtimeEnd === 'closed') {
                $closePeer();
            }
            $log = fopen('php://memory', 'w+b');
            self::assertIsResource($log);
            $loop = new Loop($channel, $log, 'b1', 'e1');
            $started = hrtime(true);
            $stopReading = static function () use ($theirs): void {
                self::assertTrue(ocean_probe_shutdown($theirs, 'read'));
            };
            $result = $loop->run($handler instanceof \Closure ? $handler($stopReading) : $handler);
            $ms = (hrtime(true) - $started) / 1e6;
            $written = '';
            if (!$closed) {
                stream_set_blocking($peer, false);
                while (($chunk = fread($peer, 1 << 16)) !== false && $chunk !== '') {
                    $written .= $chunk;
                }
            }
        } finally {
            $closePeer();
        }

        $frames = [];
        for ($offset = 0; $offset < \strlen($written); $offset += 4 + Codec::u32At($written, $offset)) {
            $frames[] = substr($written, $offset, 4 + Codec::u32At($written, $offset));
        }
        rewind($log);
        if (\function_exists('ocean_probe_live_operations')) {
            self::assertSame(0, ocean_probe_live_operations(), 'no operation is left in the extension');
        }

        return ['result' => $result, 'frames' => $frames, 'log' => (string) stream_get_contents($log), 'ms' => $ms];
    }

    /**
     * A handler by target, which records what each sleep returned in
     * $slept:
     * - /sleep/N sleeps N ms, then answers 200 with the target;
     * - /throw/N sleeps N ms, then throws;
     * - /stop-reading makes the runtime's end stop reading, then answers.
     *
     * @param array<string, Result<null, AsyncError>> $slept
     * @param (\Closure(): void)|null                 $stopReading
     */
    private static function sleeping(array &$slept = [], ?\Closure $stopReading = null): RequestHandler
    {
        return self::handler(static function (RequestFrame $request) use (&$slept, $stopReading): ResponseFrame {
            $target = $request->target;
            if ($target === '/stop-reading') {
                \assert($stopReading !== null);
                $stopReading();

                return new ResponseFrame(200, [], $target);
            }
            [, $kind, $milliseconds] = explode('/', $target);
            $result = Async::sleep((int) $milliseconds);
            $slept[$target] = $result;
            if ($kind === 'throw') {
                throw new \RuntimeException('boom after ' . $result->match(
                    ok: static fn (): string => 'Ok',
                    err: static fn (AsyncError $error): string => $error->name,
                ));
            }

            return new ResponseFrame($result->isOk() ? 200 : 503, [], $target);
        });
    }

    /**
     * @param \Closure(RequestFrame): ResponseFrame $answer
     */
    private static function handler(\Closure $answer): RequestHandler
    {
        return new readonly class($answer) implements RequestHandler {
            /** @param \Closure(RequestFrame): ResponseFrame $answer */
            public function __construct(private \Closure $answer) {}

            public function handle(RequestFrame $request): ResponseFrame
            {
                return ($this->answer)($request);
            }
        };
    }

    /**
     * The frame at $index of a run, failing clearly when it was not written.
     *
     * @param array{frames: list<string>, ...} $run
     */
    private static function frame(array $run, int $index): string
    {
        self::assertArrayHasKey($index, $run['frames'], \sprintf('frame %d was not written (frames written: %d)', $index, \count($run['frames'])));

        return $run['frames'][$index];
    }

    /**
     * The frames after the ready frame, in the order written, each as
     * "id status body" or "id cancelled".
     *
     * @param array{frames: list<string>, ...} $run
     *
     * @return list<string>
     */
    private static function described(array $run): array
    {
        self::assertSame(Codec::readyFrame('b1', 'e1'), self::frame($run, 0), 'the ready frame first');

        return array_map(static function (string $frame): string {
            if ($frame[4] === "\x06") {
                self::assertSame(13, \strlen($frame), 'a cancelled frame is its request id only');

                return self::idOf($frame) . ' cancelled';
            }
            [$status, , $body] = self::decodeResponse($frame);

            return self::idOf($frame) . " {$status} {$body}";
        }, \array_slice($run['frames'], 1));
    }

    /**
     * @param array<string, Result<null, AsyncError>> $slept
     *
     * @return array<string, Result<null, AsyncError>>
     */
    private static function sorted(array $slept): array
    {
        ksort($slept);

        return $slept;
    }

    /**
     * A request frame for route 0 without parameters, length prefix
     * included, as the runtime sends it.
     */
    private static function request(int $id, string $method, string $target, string $body = ''): string
    {
        $payload = "\x01"
            . pack('JNn', $id, 0, 0)
            . pack('N', \strlen($method)) . $method
            . pack('N', \strlen($target)) . $target
            . pack('N', 0)
            . pack('N', \strlen($body)) . $body;

        return pack('N', \strlen($payload)) . $payload;
    }

    /** A cancel frame for request $id, as the runtime sends it. */
    private static function cancel(int $id): string
    {
        return pack('NCJ', 9, 5, $id);
    }

    /**
     * Decodes a response frame as the runtime would.
     *
     * @return array{int, list<array{string, string}>, string}
     */
    private static function decodeResponse(string $frame): array
    {
        self::assertSame("\x02", $frame[4], 'a response frame');
        $offset = 5 + 8;
        $status = (\ord($frame[$offset]) << 8) | \ord($frame[$offset + 1]);
        $offset += 2;
        $count = Codec::u32At($frame, $offset);
        $offset += 4;
        $take = static function () use ($frame, &$offset): string {
            $length = Codec::u32At($frame, $offset);
            $field = substr($frame, $offset + 4, $length);
            $offset += 4 + $length;

            return $field;
        };
        $headers = [];
        for ($i = 0; $i < $count; $i++) {
            $headers[] = [$take(), $take()];
        }
        $body = $take();
        self::assertSame(\strlen($frame), $offset, 'nothing after the body');

        return [$status, $headers, $body];
    }

    /** The request id a response or cancelled frame carries. */
    private static function idOf(string $frame): int
    {
        return (Codec::u32At($frame, 5) << 32) | Codec::u32At($frame, 9);
    }

    /**
     * @param Result<null, FrameError|AsyncError> $result
     */
    private static function errorOf(Result $result): FrameError|AsyncError
    {
        return $result->match(
            ok: static fn (): never => self::fail('expected an error, got a value'),
            err: static fn (FrameError|AsyncError $error): FrameError|AsyncError => $error,
        );
    }
}
