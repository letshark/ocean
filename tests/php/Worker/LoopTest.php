<?php

declare(strict_types=1);

namespace Ocean\Tests\Worker;

use Ocean\Result;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\FrameStream;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Loop;
use Ocean\Worker\RequestHandler;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(Loop::class)]
final class LoopTest extends TestCase
{
    private const string STOP = "\x00\x00\x00\x01\x04";

    public function testSendsReadyThenAnswersEachRequestUntilTheStopFrame(): void
    {
        $run = self::runLoop(
            self::request(1, 'GET', '/a') . self::request(2, 'POST', '/b', 'body') . self::STOP . self::request(3, 'GET', '/never'),
            self::handler(static fn (RequestFrame $request): ResponseFrame => new ResponseFrame(
                200,
                [['x-target', $request->target]],
                "{$request->method} {$request->body}",
            )),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(Codec::readyFrame('b1', 'e1'), self::frame($run, 0));
        self::assertSame(
            [[200, [['x-target', '/a']], 'GET '], [200, [['x-target', '/b']], 'POST body']],
            array_map(self::decodeResponse(...), \array_slice($run['frames'], 1)),
        );
        self::assertSame([1, 2], array_map(self::responseId(...), \array_slice($run['frames'], 1)), 'each response carries its request id');
        self::assertSame('', $run['log']);
    }

    public function testIgnoresACancelForARequestItAlreadyAnswered(): void
    {
        $run = self::runLoop(
            self::request(1, 'GET', '/a') . self::cancel(1) . self::cancel(99) . self::request(2, 'GET', '/b') . self::STOP,
            self::handler(static fn (RequestFrame $request): ResponseFrame => new ResponseFrame(200, [], $request->target)),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame([1, 2], array_map(self::responseId(...), \array_slice($run['frames'], 1)));
        self::assertSame([[200, [], '/a'], [200, [], '/b']], array_map(self::decodeResponse(...), \array_slice($run['frames'], 1)));
        self::assertSame('', $run['log']);
    }

    public function testEndsCleanlyWhenTheInputEnds(): void
    {
        $run = self::runLoop(self::request(1, 'GET', '/only'), self::handler(static fn (): ResponseFrame => new ResponseFrame(204, [], '')));

        self::assertTrue($run['result']->isOk());
        self::assertCount(2, $run['frames']);
        self::assertSame([204, [], ''], self::decodeResponse(self::frame($run, 1)));
    }

    public function testAnExceptionCostsOneRequestNotTheWorker(): void
    {
        $run = self::runLoop(
            self::request(5, 'GET', '/throw') . self::request(6, 'GET', '/fine') . self::STOP,
            self::handler(static fn (RequestFrame $request): ResponseFrame => $request->target === '/throw'
                ? throw new \RuntimeException('boom')
                : new ResponseFrame(200, [], 'fine')),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(
            [500, [['content-type', 'text/plain; charset=utf-8']], "Internal Server Error\n"],
            self::decodeResponse(self::frame($run, 1)),
        );
        self::assertSame(5, self::responseId(self::frame($run, 1)), 'the 500 answers the request that failed');
        self::assertSame([200, [], 'fine'], self::decodeResponse(self::frame($run, 2)));
        self::assertStringContainsString('ocean-worker: uncaught RuntimeException: boom in ', $run['log']);
        self::assertStringContainsString('answering GET /throw with 500', $run['log']);
    }

    public function testAResponseThatCannotBeSentBecomesA500(): void
    {
        $run = self::runLoop(
            self::request(9, 'GET', '/bad') . self::STOP,
            self::handler(static fn (): ResponseFrame => new ResponseFrame(42, [], 'no')),
        );

        self::assertTrue($run['result']->isOk());
        self::assertSame(500, self::decodeResponse(self::frame($run, 1))[0]);
        self::assertSame(9, self::responseId(self::frame($run, 1)));
        self::assertStringContainsString('the response to GET /bad cannot be sent (InvalidStatus)', $run['log']);
    }

    public function testABrokenChannelEndsTheLoopWithAnError(): void
    {
        $answering = self::handler(static fn (): ResponseFrame => new ResponseFrame(200, [], ''));

        $unknownKind = self::runLoop("\x00\x00\x00\x01\x09", $answering);
        self::assertSame(FrameError::UnexpectedKind, self::errorOf($unknownKind['result']));

        $cutShort = self::runLoop("\x00\x00\x00\x09\x01", $answering);
        self::assertSame(FrameError::StreamEnded, self::errorOf($cutShort['result']));
    }

    public function testAnOutputThatCannotBeWrittenEndsTheLoopBeforeAnyRequest(): void
    {
        $path = tempnam(sys_get_temp_dir(), 'ocean-loop-');
        self::assertIsString($path);
        $readOnly = fopen($path, 'r');
        self::assertIsResource($readOnly);
        $called = false;

        try {
            $loop = new Loop(new FrameStream(self::memory(self::request(1, 'GET', '/'))), new FrameStream($readOnly), self::memory(''), 'b1', 'e1');
            $result = $loop->run(self::handler(static function () use (&$called): ResponseFrame {
                $called = true;

                return new ResponseFrame(200, [], '');
            }));
        } finally {
            fclose($readOnly);
            unlink($path);
        }

        self::assertSame(FrameError::WriteFailed, self::errorOf($result));
        self::assertFalse($called, 'no request is read before the ready frame is sent');
    }

    /**
     * Runs a loop on $input with $handler.
     *
     * @return array{result: Result<null, FrameError>, frames: list<string>, log: string}
     */
    private static function runLoop(string $input, RequestHandler $handler): array
    {
        $output = self::memory('');
        $log = self::memory('');
        $result = (new Loop(new FrameStream(self::memory($input)), new FrameStream($output), $log, 'b1', 'e1'))->run($handler);

        rewind($output);
        $written = stream_get_contents($output);
        self::assertIsString($written);
        $frames = [];
        for ($offset = 0; $offset < \strlen($written); $offset += 4 + Codec::u32At($written, $offset)) {
            $frames[] = substr($written, $offset, 4 + Codec::u32At($written, $offset));
        }
        rewind($log);

        return ['result' => $result, 'frames' => $frames, 'log' => (string) stream_get_contents($log)];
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

    /** The request id a response frame carries. */
    private static function responseId(string $frame): int
    {
        return (Codec::u32At($frame, 5) << 32) | Codec::u32At($frame, 9);
    }

    /**
     * @return resource
     */
    private static function memory(string $bytes): mixed
    {
        $stream = fopen('php://memory', 'w+b');
        self::assertIsResource($stream);
        fwrite($stream, $bytes);
        rewind($stream);

        return $stream;
    }

    /**
     * @param Result<null, FrameError> $result
     */
    private static function errorOf(Result $result): FrameError
    {
        return $result->match(
            ok: static fn (): never => self::fail('expected an error, got a value'),
            err: static fn (FrameError $error): FrameError => $error,
        );
    }
}
