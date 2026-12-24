<?php

declare(strict_types=1);

namespace Ocean\Worker;

use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;

/**
 * Answers one request in a worker. The worker loop calls it once per
 * request; an exception it throws becomes a 500 for that request only.
 */
interface RequestHandler
{
    public function handle(RequestFrame $request): ResponseFrame;
}
