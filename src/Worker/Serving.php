<?php

declare(strict_types=1);

namespace Ocean\Worker;

use Ocean\Async\AsyncError;
use Ocean\Async\Scheduler;
use Ocean\Async\Task;
use Ocean\Result;
use Ocean\Worker\Frame\CancelFrame;
use Ocean\Worker\Frame\Codec;
use Ocean\Worker\Frame\FrameChannel;
use Ocean\Worker\Frame\FrameError;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Frame\StopFrame;

/**
 * One run of the worker loop (ADR-0015 point 7). A task reads the
 * channel; each request runs as a task of its own, in a scope of its own
 * (Scheduler::spawn()), and its response is written once it is ready, in
 * the order the requests finish.
 *
 * - A `cancel` cancels the request's scope. The request runs on to its
 *   end, its calls returning AsyncError::Cancelled, and the worker sends
 *   `cancelled` instead of its response. A `cancel` for a request whose
 *   response is already on its way, or that the worker never had, is
 *   ignored.
 * - `stop`, or the end of the input, ends the reading; the requests in
 *   flight finish and are answered, within the runtime's limit.
 * - A broken channel ends the reading, cancels every request in flight,
 *   and nothing more is written.
 *
 * Each frame is written by a task of its own: the request's scope may have
 * ended (cancelled), and an ended scope starts no operation.
 *
 * @internal Ocean\Worker\Loop runs it.
 */
final class Serving
{
    /** @var array<int, Task> the requests in flight, by id: read, and not answered yet */
    private array $inFlight = [];

    /** @var array<int, true> the requests in flight the runtime cancelled, by id */
    private array $cancelled = [];

    /** The task that reads the channel, once the ready frame is sent. */
    private ?Task $reader = null;

    /** Why the channel broke, first failure only; once set, nothing more is written. */
    private FrameError|AsyncError|null $failure = null;

    /**
     * @param resource $log where application failures are reported
     */
    private function __construct(
        private readonly Scheduler $scheduler,
        private readonly FrameChannel $channel,
        private readonly RequestHandler $handler,
        private readonly mixed $log,
    ) {}

    /**
     * Runs the scheduler: sends $readyFrame, then serves requests with
     * $handler until a stop frame or the end of the input, and until every
     * request in flight has been answered (Ok); or until the channel breaks
     * (Err).
     *
     * @param resource $log
     *
     * @return Result<null, FrameError|AsyncError>
     */
    public static function run(FrameChannel $channel, RequestHandler $handler, mixed $log, string $readyFrame): Result
    {
        $serving = Scheduler::run(static function () use ($channel, $handler, $log, $readyFrame): self {
            $serving = new self(Scheduler::current(), $channel, $handler, $log);
            $serving->begin($readyFrame);

            return $serving;
        });

        return $serving->failure === null ? Result::ok(null) : Result::err($serving->failure);
    }

    /** Sends the ready frame, then starts reading; no request is read before it is sent. */
    private function begin(string $readyFrame): void
    {
        $this->channel->write($readyFrame)->match(
            ok: function (): void {
                $this->reader = $this->scheduler->spawn($this->read(...));
            },
            err: $this->fail(...),
        );
    }

    /** The reader's task: reads frames until a stop, the end of the input, or a failure. */
    private function read(): void
    {
        while (true) {
            $message = $this->channel
                ->read()
                ->andThen(static fn (?string $payload): Result => $payload === null
                    ? Result::ok(null)
                    : Codec::decodeRuntimeMessage($payload))
                ->match(
                    ok: static fn (RequestFrame|StopFrame|CancelFrame|null $message): RequestFrame|StopFrame|CancelFrame|null => $message,
                    err: static fn (FrameError|AsyncError $error): FrameError|AsyncError => $error,
                );

            if ($message instanceof RequestFrame) {
                $this->start($message);
            } elseif ($message instanceof CancelFrame) {
                $this->cancel($message->id);
            } elseif ($message instanceof StopFrame || $message === null) {
                // Take no new request; the requests in flight finish.
                return;
            } else {
                // A broken channel, or the reader cancelled by a failed write.
                $this->fail($message);

                return;
            }
        }
    }

    private function start(RequestFrame $request): void
    {
        $this->inFlight[$request->id] = $this->scheduler->spawn(function () use ($request): void {
            $this->serve($request);
        });
    }

    /**
     * Ends the scope of request $id, if it is in flight. Otherwise its
     * response is already on its way, which frees its slot in the runtime.
     */
    private function cancel(int $id): void
    {
        $task = $this->inFlight[$id] ?? null;
        if ($task === null) {
            return;
        }
        $this->cancelled[$id] = true;
        $task->cancel();
    }

    /** A request's task: handles it, then writes its response or `cancelled`. */
    private function serve(RequestFrame $request): void
    {
        try {
            $response = $this->handler->handle($request);
        } catch (\Throwable $error) {
            $response = $error;
        }
        $id = $request->id;
        $cancelled = isset($this->cancelled[$id]);
        unset($this->inFlight[$id], $this->cancelled[$id]);

        if ($response instanceof \Throwable) {
            $this->report(\sprintf(
                'uncaught %s: %s in %s:%d, %s %s %s',
                $response::class,
                $response->getMessage(),
                $response->getFile(),
                $response->getLine(),
                $cancelled ? 'in' : 'answering',
                $request->method,
                $cancelled ? "{$request->target}, which was cancelled" : "{$request->target} with 500",
            ));
        }
        if ($this->failure !== null) {
            return;
        }
        $frame = $cancelled ? Codec::cancelledFrame($id) : $this->responseFrame($request, $response);
        $this->scheduler->spawn(function () use ($frame): void {
            $this->channel->write($frame)->match(
                ok: static function (): void {},
                err: $this->fail(...),
            );
        });
    }

    /** The response frame for $request; a failure becomes a 500. */
    private function responseFrame(RequestFrame $request, ResponseFrame|\Throwable $response): string
    {
        if ($response instanceof \Throwable) {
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
     * The channel broke: the reader stops, every request in flight is
     * cancelled, and nothing more is written. The first failure is kept.
     */
    private function fail(FrameError|AsyncError $failure): void
    {
        if ($this->failure !== null) {
            return;
        }
        $this->failure = $failure;
        $this->reader?->cancel();
        foreach ($this->inFlight as $task) {
            $task->cancel();
        }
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
