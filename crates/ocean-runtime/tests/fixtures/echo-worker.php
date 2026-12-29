<?php

declare(strict_types=1);

// A worker for crates/ocean-runtime/tests/php_frames.rs: sends the ready
// frame for build "echo" and the ocean extension that is loaded, then
// answers every request with its headers, then its method, target, route
// and parameters as headers, and its body as the body, until a stop frame
// or the end of stdin. A parameter is echoed as "int:<value>" or
// "string:<value>", so its PHP type shows. A cancel is answered with
// cancelled for the same id. Any frame error ends it with exit code 1 and
// the error's name on stderr.

require \dirname(__DIR__, 4) . '/vendor/autoload.php';

use Ocean\Worker\Frame\CancelFrame;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\FrameStream;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Frame\StopFrame;

$input = new FrameStream(\STDIN);
$output = new FrameStream(\STDOUT);
$fail = static function (FrameError $error): never {
    fwrite(\STDERR, "frame error: {$error->name}\n");
    exit(1);
};

$output->write(Codec::readyFrame('echo', (string) phpversion('ocean')))->match(ok: static fn (): null => null, err: $fail);

while (true) {
    $payload = $input->read()->match(ok: static fn (?string $payload): ?string => $payload, err: $fail);
    if ($payload === null) {
        exit(0);
    }

    $message = Codec::decodeRuntimeMessage($payload)->match(
        ok: static fn (RequestFrame|StopFrame|CancelFrame $message): RequestFrame|StopFrame|CancelFrame => $message,
        err: $fail,
    );
    if ($message instanceof StopFrame) {
        exit(0);
    }
    if ($message instanceof CancelFrame) {
        $output->write(Codec::cancelledFrame($message->id))->match(ok: static fn (): null => null, err: $fail);

        continue;
    }

    $params = array_map(
        static fn (int|string $param): array => ['x-param', \is_int($param) ? "int:{$param}" : "string:{$param}"],
        $message->params,
    );
    $response = new ResponseFrame(
        200,
        [
            ...$message->headers,
            ['x-method', $message->method],
            ['x-target', $message->target],
            ['x-route', (string) $message->route],
            ...$params,
        ],
        $message->body,
    );
    $frame = Codec::encodeResponse($message->id, $response)->match(ok: static fn (string $frame): string => $frame, err: $fail);
    $output->write($frame)->match(ok: static fn (): null => null, err: $fail);
}
