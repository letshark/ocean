<?php

declare(strict_types=1);

// A worker for crates/ocean-runtime/tests/php_frames.rs: sends the ready
// frame, then answers every request with its headers, method and target as
// headers and its body as the body, until a stop frame or the end of stdin.
// Any frame error ends it with exit code 1 and the error's name on stderr.

require \dirname(__DIR__, 4) . '/vendor/autoload.php';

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

$output->write(Codec::readyFrame())->match(ok: static fn (): null => null, err: $fail);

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
        exit(0);
    }

    $response = new ResponseFrame(
        200,
        [...$message->headers, ['x-method', $message->method], ['x-target', $message->target]],
        $message->body,
    );
    $frame = Codec::encodeResponse($response)->match(ok: static fn (string $frame): string => $frame, err: $fail);
    $output->write($frame)->match(ok: static fn (): null => null, err: $fail);
}
