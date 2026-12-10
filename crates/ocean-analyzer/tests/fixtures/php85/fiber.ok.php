<?php

declare(strict_types=1);

namespace Fixture\Fiber;

$fiber = new \Fiber(static function (int $start): int {
    $next = \Fiber::suspend($start + 1);

    return \is_int($next) ? $next * 2 : 0;
});
$first = $fiber->start(1);
$fiber->resume(10);
echo var_export($first, true), ' ', var_export($fiber->getReturn(), true), "\n";
