<?php

declare(strict_types=1);

namespace Ocean\Worker;

use Ocean\Async\AsyncError;
use Ocean\Result;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameChannel;
use Ocean\Worker\Frame\FrameError;

/**
 * The life of a PHP worker (ADR-0015): it boots once, sends the ready
 * frame, then serves requests until the runtime sends the stop frame or
 * closes its input.
 *
 * Requests are served concurrently, each as a task of the worker's
 * scheduler in a scope of its own, and each response is written when it is
 * ready (point 7). The runtime alone limits how many are in flight; the
 * worker takes what it is sent. A `cancel` ends its request's scope, and
 * the worker answers `cancelled` instead of the response. `stop` lets the
 * requests in flight finish. Request-scoped services (#[RequestScoped])
 * are built inside the request's task, so they belong to that request.
 *
 * An application failure costs one request, not the worker: an exception
 * from the handler, or a response that cannot be encoded, is logged and
 * answered with 500. A broken channel to the runtime ends the loop with an
 * error; the worker then exits, and the runtime replaces it.
 */
final readonly class Loop
{
    /**
     * @param resource $log       where application failures are reported;
     *                            stderr in a worker, which the runtime
     *                            passes on
     * @param string   $build     the id of the artifact build this worker
     *                            loaded, announced in the ready frame
     * @param string   $extension the version of the ocean extension this
     *                            worker runs on, announced in the ready frame
     */
    public function __construct(
        private FrameChannel $channel,
        private mixed $log,
        private string $build,
        private string $extension,
    ) {}

    /**
     * The loop on the worker's stdin and stdout, one socket whose other end
     * the runtime holds, and stderr, as the runtime starts it, for the
     * artifact build $build. It announces the ocean extension that is
     * loaded; the worker script has checked its version before.
     */
    public static function onStdio(string $build): self
    {
        return new self(
            FrameChannel::open(0, 1),
            \STDERR,
            $build,
            (string) phpversion(Extension::NAME),
        );
    }

    /**
     * Runs the worker's scheduler: sends the ready frame, then serves
     * requests with $handler until a stop frame or the end of the input,
     * and until the requests in flight are answered (Ok); or until the
     * channel breaks (Err).
     *
     * @return Result<null, FrameError|AsyncError>
     */
    public function run(RequestHandler $handler): Result
    {
        return Serving::run($this->channel, $handler, $this->log, Codec::readyFrame($this->build, $this->extension));
    }
}
