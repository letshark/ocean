<?php

declare(strict_types=1);

namespace Ocean\Worker\Frame;

/**
 * The runtime asks the worker to end request $id (RequestFrame::$id): its
 * client went away, or it timed out.
 */
final readonly class CancelFrame
{
    public function __construct(
        public int $id,
    ) {}
}
