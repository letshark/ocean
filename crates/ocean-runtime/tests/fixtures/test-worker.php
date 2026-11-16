<?php

declare(strict_types=1);

// A worker for crates/ocean-runtime/tests/pool.rs, on Ocean\Worker\Frame.
// The first argument picks a behaviour:
//   normal        answers requests until a stop frame or the end of stdin
//   ignore-stop   like normal, but hangs on a stop frame instead of exiting
//   version-2     announces protocol version 2 in its ready frame
//   never-ready   never sends its ready frame
//   exit-at-boot  exits with 3 before its ready frame
// Routes: /hello, /echo (method header, body unchanged), /pid, /crash (the
// worker kills itself after reading the request), /sleep?ms=N.

require \dirname(__DIR__, 4) . '/vendor/autoload.php';

use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\FrameStream;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Frame\StopFrame;

$mode = $argv[1] ?? 'normal';
if ($mode === 'exit-at-boot') {
    exit(3);
}
if ($mode === 'never-ready') {
    sleep(600);
    exit(0);
}

$input = new FrameStream(\STDIN);
$output = new FrameStream(\STDOUT);
$fail = static function (FrameError $error): never {
    fwrite(\STDERR, "test worker: frame error {$error->name}\n");
    exit(1);
};

$ready = $mode === 'version-2' ? pack('NCn', 3, 3, 2) : Codec::readyFrame();
$output->write($ready)->match(ok: static fn (): null => null, err: $fail);

while (true) {
    $payload = $input->read()->match(ok: static fn (?string $payload): ?string => $payload, err: $fail);
    if ($payload === null) {
        exit(0);
    }

    $message = Codec::decodeRuntimeMessage($payload)->match(
        ok: static fn (RequestFrame|StopFrame $message): RequestFrame|StopFrame => $message,
        err: $fail,
    );
    if ($message instanceof StopFrame) {
        if ($mode === 'ignore-stop') {
            sleep(600);
        }
        exit(0);
    }

    $frame = Codec::encodeResponse(respond($message))->match(ok: static fn (string $frame): string => $frame, err: $fail);
    $output->write($frame)->match(ok: static fn (): null => null, err: $fail);
}

function respond(RequestFrame $request): ResponseFrame
{
    $path = strtok($request->target, '?');
    parse_str((string) parse_url($request->target, \PHP_URL_QUERY), $query);

    return match ($path) {
        '/hello' => new ResponseFrame(200, [['content-type', 'text/plain; charset=utf-8']], 'Hello, World!'),
        '/echo' => new ResponseFrame(200, [['x-method', $request->method]], $request->body),
        '/pid' => new ResponseFrame(200, [], (string) getmypid()),
        '/crash' => crash(),
        '/sleep' => sleepFor(max(0, (int) ($query['ms'] ?? 0))),
        default => new ResponseFrame(404, [], 'Not Found'),
    };
}

/** Ends the worker as a fatal crash would, in the middle of a request. */
function crash(): never
{
    posix_kill(getmypid(), 9);
    exit(1);
}

function sleepFor(int $milliseconds): ResponseFrame
{
    usleep(1000 * $milliseconds);

    return new ResponseFrame(200, [], 'slept');
}
