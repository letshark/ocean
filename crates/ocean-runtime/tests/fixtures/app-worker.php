<?php

declare(strict_types=1);

// A worker the way an application runs one: Ocean\Worker\StrayOutput at
// boot, then Ocean\Worker\Loop with a request handler. Used by
// crates/ocean-runtime/tests/worker_loop.rs. Routes: /hello, /pid, /noisy
// (prints to stdout and triggers a warning, then answers), /throw (throws),
// /bad-status (answers with status 42, which cannot be encoded), /fatal
// (exhausts its memory limit, a fatal error that ends the worker).

require \dirname(__DIR__, 4) . '/vendor/autoload.php';

use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\Loop;
use Ocean\Worker\RequestHandler;
use Ocean\Worker\StrayOutput;

StrayOutput::toStderr();

$handler = new readonly class implements RequestHandler {
    public function handle(RequestFrame $request): ResponseFrame
    {
        return match (strtok($request->target, '?')) {
            '/hello' => new ResponseFrame(200, [['content-type', 'text/plain; charset=utf-8']], 'Hello, World!'),
            '/pid' => new ResponseFrame(200, [], (string) getmypid()),
            '/noisy' => $this->noisy(),
            '/throw' => throw new \RuntimeException('boom from the application'),
            '/bad-status' => new ResponseFrame(42, [], 'no'),
            '/fatal' => $this->exhaustMemory(),
            default => new ResponseFrame(404, [], 'Not Found'),
        };
    }

    private function noisy(): ResponseFrame
    {
        echo "stray output from the application\n";
        trigger_error('a warning from the application', \E_USER_WARNING);

        return new ResponseFrame(200, [], 'still fine');
    }

    /** A fatal error, which no handler catches: the worker ends. */
    private function exhaustMemory(): ResponseFrame
    {
        ini_set('memory_limit', '8M');

        return new ResponseFrame(200, [], str_repeat('x', 16 * 1024 * 1024));
    }
};

// $build is set by the artifact's worker script that requires this file.
exit(Loop::onStdio($build ?? 'test')->run($handler)->isOk() ? 0 : 1);
