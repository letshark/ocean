<?php

declare(strict_types=1);

// A worker on Ocean\Worker\Loop, which serves several requests at once, for
// the pool and dispatch tests of ocean-runtime. It announces the build
// "test". Routes:
//   /pid          answers with the worker's pid
//   /sleep?ms=N   waits N ms on the extension's timer, then answers 200 with
//                 the worker's pid; cancelled meanwhile, the loop answers
//                 cancelled instead
//   /crash        kills the worker in the middle of the request

require \dirname(__DIR__, 4) . '/vendor/autoload.php';

use Ocean\Async\Async;
use Ocean\Async\AsyncError;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Loop;
use Ocean\Worker\RequestHandler;
use Ocean\Worker\StrayOutput;

StrayOutput::toStderr();

$handler = new readonly class implements RequestHandler {
    public function handle(RequestFrame $request): ResponseFrame
    {
        parse_str((string) parse_url($request->target, \PHP_URL_QUERY), $query);

        return match (strtok($request->target, '?')) {
            '/pid' => new ResponseFrame(200, [], (string) getmypid()),
            '/sleep' => Async::sleep(max(0, (int) ($query['ms'] ?? 0)))->match(
                ok: static fn (): ResponseFrame => new ResponseFrame(200, [], (string) getmypid()),
                err: static fn (AsyncError $error): ResponseFrame => new ResponseFrame(503, [], $error->name),
            ),
            '/crash' => $this->crash(),
            default => new ResponseFrame(404, [], 'Not Found'),
        };
    }

    /** Ends the worker as a fatal crash would, with requests in flight. */
    private function crash(): never
    {
        posix_kill(getmypid(), 9);
        exit(1);
    }
};

exit(Loop::onStdio('test')->run($handler)->isOk() ? 0 : 1);
