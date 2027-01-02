<?php

declare(strict_types=1);

// A worker for crates/ocean-runtime/tests/pool.rs, on Ocean\Worker\Frame.
// The first argument picks a behaviour:
//   normal        answers requests until a stop frame or the end of stdin
//   ignore-stop   like normal, but hangs on a stop frame instead of exiting
//   version-2     sends the ready frame of protocol version 2
//   other-build   announces the build "other"
//   other-extension
//                 announces the ocean extension "0.0.0-other"
//   wrong-id      answers with the request id plus one
//   cancelled-unasked
//                 answers each request with cancelled, though it was not
//                 cancelled
//   ready-again   answers each request with a second ready frame
//   never-ready   never sends its ready frame
//   exit-at-boot  exits with 3 before its ready frame
//   slow-boot     like normal, but waits 300 ms before its ready frame
//   exit-at-boot-if
//                 waits 200 ms, then exits with 3 before its ready frame
//                 while the file the second argument names exists, like
//                 normal otherwise
//   deaf-if       while the file the second argument names exists, shuts
//                 down the reading side of its socket before its ready
//                 frame, then waits: every write to it fails. Like normal
//                 otherwise
// It announces the build in $build, which the artifact's worker script sets,
// or "test" when it runs on its own (tests/pool.rs), and the ocean extension
// that is loaded. It serves one request at a time and ignores cancel
// frames, as a worker busy in PHP that never waits would.
// Routes: /hello, /echo (method header, body unchanged), /pid, /crash (the
// worker kills itself after reading the request), /sleep?ms=N, /grow?mb=N
// (keeps N MiB allocated, to cross a memory limit), /raw?status=N (answers
// with that status and a header PHP must not set: transfer-encoding),
// /quit (answers, then the worker exits with 0 on its own), /hang-up (shuts
// down the writing side of its socket and waits, unanswered). A request whose
// route has parameters is answered with the route id in x-route and the
// parameters as a JSON list, typed as they arrived.

require \dirname(__DIR__, 4) . '/vendor/autoload.php';

use Ocean\Worker\Frame\CancelFrame;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\FrameStream;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Frame\StopFrame;

$mode = $argv[1] ?? 'normal';
if ($mode === 'exit-at-boot-if') {
    usleep(200_000);
}
if ($mode === 'exit-at-boot' || ($mode === 'exit-at-boot-if' && file_exists($argv[2] ?? ''))) {
    exit(3);
}
if ($mode === 'never-ready') {
    sleep(600);
    exit(0);
}
if ($mode === 'slow-boot') {
    usleep(300_000);
}
if ($mode === 'deaf-if' && file_exists($argv[2] ?? '')) {
    // PHP has no shutdown(2) for its standard streams: Perl shuts the
    // socket down, then runs this script again as a deaf worker.
    pcntl_exec('/usr/bin/perl', [
        '-e',
        'shutdown(STDIN, 0) or die "shutdown: $!\n"; exec @ARGV or die "exec: $!\n"',
        \PHP_BINARY,
        __FILE__,
        'deaf',
    ]);
    exit(1);
}

$input = new FrameStream(\STDIN);
$output = new FrameStream(\STDOUT);
$fail = static function (FrameError $error): never {
    fwrite(\STDERR, "test worker: frame error {$error->name}\n");
    exit(1);
};

$extension = (string) phpversion('ocean');
$ready = match ($mode) {
    // Version 2's ready frame: the version and the build id, nothing more.
    'version-2' => pack('NCnN', 9, 3, 2, 2) . 'b1',
    'other-build' => Codec::readyFrame('other', $extension),
    'other-extension' => Codec::readyFrame($build ?? 'test', '0.0.0-other'),
    default => Codec::readyFrame($build ?? 'test', $extension),
};
$output->write($ready)->match(ok: static fn (): null => null, err: $fail);
if ($mode === 'deaf') {
    sleep(600);
    exit(0);
}
$answerTo = static fn (RequestFrame $request): int => $mode === 'wrong-id' ? $request->id + 1 : $request->id;

while (true) {
    $payload = $input->read()->match(ok: static fn (?string $payload): ?string => $payload, err: $fail);
    if ($payload === null) {
        exit(0);
    }

    $message = Codec::decodeRuntimeMessage($payload)->match(
        ok: static fn (RequestFrame|StopFrame|CancelFrame $message): RequestFrame|StopFrame|CancelFrame => $message,
        err: $fail,
    );
    if ($message instanceof CancelFrame) {
        continue;
    }
    if ($message instanceof StopFrame) {
        if ($mode === 'ignore-stop') {
            sleep(600);
        }
        exit(0);
    }
    if ($message->target === '/hang-up') {
        // The runtime then reads the end of the output of a worker still
        // running. Should the shutdown fail, the request hangs instead.
        pcntl_exec('/usr/bin/perl', ['-e', 'shutdown(STDOUT, 1); sleep 600']);
        exit(1);
    }

    $frame = match ($mode) {
        'cancelled-unasked' => Codec::cancelledFrame($message->id),
        'ready-again' => $ready,
        default => Codec::encodeResponse($answerTo($message), respond($message))->match(ok: static fn (string $frame): string => $frame, err: $fail),
    };
    $output->write($frame)->match(ok: static fn (): null => null, err: $fail);
    if ($message->target === '/quit') {
        exit(0);
    }
}

function respond(RequestFrame $request): ResponseFrame
{
    $path = strtok($request->target, '?');
    parse_str((string) parse_url($request->target, \PHP_URL_QUERY), $query);
    if ($request->params !== []) {
        return new ResponseFrame(
            200,
            [['x-route', (string) $request->route]],
            json_encode($request->params, \JSON_THROW_ON_ERROR | \JSON_UNESCAPED_SLASHES | \JSON_UNESCAPED_UNICODE),
        );
    }

    return match ($path) {
        '/hello' => new ResponseFrame(200, [['content-type', 'text/plain; charset=utf-8']], 'Hello, World!'),
        '/echo' => new ResponseFrame(200, [['x-method', $request->method]], $request->body),
        '/pid' => new ResponseFrame(200, [], (string) getmypid()),
        '/quit' => new ResponseFrame(200, [], 'bye'),
        '/crash' => crash(),
        '/sleep' => sleepFor(max(0, (int) ($query['ms'] ?? 0))),
        '/grow' => grow(max(0, (int) ($query['mb'] ?? 0))),
        '/raw' => new ResponseFrame(
            (int) ($query['status'] ?? 200),
            [['transfer-encoding', 'chunked'], ['x-raw', 'yes']],
            'raw',
        ),
        default => new ResponseFrame(404, [], 'Not Found'),
    };
}

/** Ends the worker as a fatal crash would, in the middle of a request. */
function crash(): never
{
    posix_kill(getmypid(), 9);
    exit(1);
}

/** Keeps $megabytes MiB allocated for the rest of the worker's life. */
function grow(int $megabytes): ResponseFrame
{
    static $ballast = [];
    $ballast[] = str_repeat("\x01", $megabytes * 1024 * 1024);

    return new ResponseFrame(200, [], (string) (memory_get_usage(true) >> 20));
}

function sleepFor(int $milliseconds): ResponseFrame
{
    usleep(1000 * $milliseconds);

    return new ResponseFrame(200, [], 'slept');
}
