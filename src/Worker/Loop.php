<?php

declare(strict_types=1);

namespace Ocean\Worker;

use Ocean\Result;
use Ocean\Worker\Frame\CancelFrame;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\FrameStream;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Frame\StopFrame;

/**
 * The life of a PHP worker (ADR-0015): it boots once, sends the ready
 * frame, then answers one request at a time until the runtime sends the
 * stop frame or closes its input.
 *
 * A cancel frame is ignored. With one request at a time, the worker reads
 * the next frame only after it answered the last request, so a cancel
 * always names a request whose response is already on its way, which
 * frees it on the runtime's side (protocol version 3).
 *
 * An application failure costs one request, not the worker: an exception
 * from the handler, or a response that cannot be encoded, is logged and
 * answered with 500. A broken channel to the runtime ends the loop with an
 * error; the worker then exits, and the runtime replaces it.
 */
final readonly class Loop
{
    /**
     * @param resource $log   where application failures are reported; stderr
     *                        in a worker, which the runtime passes on
     * @param string   $build     the id of the artifact build this worker
     *                            loaded, announced in the ready frame
     * @param string   $extension the version of the ocean extension this
     *                            worker runs on, announced in the ready frame
     */
    public function __construct(
        private FrameStream $input,
        private FrameStream $output,
        private mixed $log,
        private string $build,
        private string $extension,
    ) {}

    /**
     * The loop on the worker's stdin, stdout and stderr, as the runtime
     * starts it, for the artifact build $build. It announces the ocean
     * extension that is loaded, or an empty version without one, which the
     * runtime refuses.
     */
    public static function onStdio(string $build): self
    {
        return new self(
            new FrameStream(\STDIN),
            new FrameStream(\STDOUT),
            \STDERR,
            $build,
            (string) phpversion(Extension::NAME),
        );
    }

    /**
     * Sends the ready frame and serves requests with $handler until a stop
     * frame or the end of the input (Ok), or until the channel breaks (Err).
     *
     * @return Result<null, FrameError>
     */
    public function run(RequestHandler $handler): Result
    {
        return $this->output
            ->write(Codec::readyFrame($this->build, $this->extension))
            ->andThen(fn (): Result => $this->serve($handler));
    }

    /**
     * @return Result<null, FrameError>
     */
    private function serve(RequestHandler $handler): Result
    {
        while (true) {
            $message = $this->input
                ->read()
                ->andThen(static fn (?string $payload): Result => $payload === null
                    ? Result::ok(null)
                    : Codec::decodeRuntimeMessage($payload))
                ->match(
                    ok: static fn (RequestFrame|StopFrame|CancelFrame|null $message): RequestFrame|StopFrame|CancelFrame|null => $message,
                    err: static fn (FrameError $error): FrameError => $error,
                );

            if ($message instanceof FrameError) {
                return Result::err($message);
            }
            if ($message instanceof CancelFrame) {
                continue;
            }
            if (!$message instanceof RequestFrame) {
                // The stop frame, or the runtime closed the input.
                return Result::ok(null);
            }

            $written = $this->output->write($this->answer($handler, $message));
            if ($written->isErr()) {
                return $written;
            }
        }
    }

    /** The response frame for $request; a failure becomes a 500. */
    private function answer(RequestHandler $handler, RequestFrame $request): string
    {
        try {
            $response = $handler->handle($request);
        } catch (\Throwable $error) {
            $this->report(sprintf(
                'uncaught %s: %s in %s:%d, answering %s %s with 500',
                $error::class,
                $error->getMessage(),
                $error->getFile(),
                $error->getLine(),
                $request->method,
                $request->target,
            ));

            return self::internalErrorFrame($request->id);
        }

        return Codec::encodeResponse($request->id, $response)->match(
            ok: static fn (string $frame): string => $frame,
            err: function (FrameError $error) use ($request): string {
                $this->report("the response to {$request->method} {$request->target} cannot be sent ({$error->name}), answering with 500");

                return self::internalErrorFrame($request->id);
            },
        );
    }

    /**
     * Writes one line to the log. The runtime logs lines that start with
     * "ocean-worker: " as errors, and any other stderr line as a warning.
     */
    private function report(string $message): void
    {
        @fwrite($this->log, "ocean-worker: {$message}\n");
    }

    private static function internalErrorFrame(int $requestId): string
    {
        return Codec::encodeResponse($requestId, new ResponseFrame(
            500,
            [['content-type', 'text/plain; charset=utf-8']],
            "Internal Server Error\n",
        ))->match(
            ok: static fn (string $frame): string => $frame,
            err: static fn (FrameError $error): never => throw new \LogicException("the 500 response must encode: {$error->name}"),
        );
    }
}
