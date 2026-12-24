<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Lint\Allow;
use Ocean\Routing\Route;

/**
 * Keeps a request in flight, so the stop check can see it complete.
 */
#[Route('GET', '/sleep/{ms}')]
final readonly class Sleep
{
    #[Allow('blocking-call', reason: 'the image check keeps requests in flight while the container stops')]
    public function __invoke(int $ms): Response
    {
        usleep(max(0, min($ms, 10_000)) * 1_000);

        return Response::text('slept');
    }
}
