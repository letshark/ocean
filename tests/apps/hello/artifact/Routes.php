<?php

declare(strict_types=1);

// The request handler of the hello app's artifact, in the shape `sea build`
// will generate (plan step 14); written by hand until then. Route N here is
// route N of the manifest's table, which the tests write from the same
// list: each route calls its Action's __invoke with the route's parameters
// in path order. No reflection, no lookup by name: the build resolved
// every class.

namespace Ocean\Artifact;

use Ocean\TestApps\Hello\Hello;
use Ocean\TestApps\Hello\Orders\ShowOrder;
use Ocean\TestApps\Hello\Tags\ShowTagPage;
use Ocean\Worker\Frame\RequestFrame;
use Ocean\Worker\Frame\ResponseFrame;
use Ocean\Worker\RequestHandler;

final readonly class Routes implements RequestHandler
{
    /** The build id, the same as the manifest's. */
    public const string BUILD = 'hello-1';

    public function handle(RequestFrame $request): ResponseFrame
    {
        $params = $request->params;

        return match ($request->route) {
            0 => (new Hello())(),
            1, 2 => (new ShowOrder())(self::int($params, 0)),
            3 => (new ShowTagPage())(self::string($params, 0), self::int($params, 1)),
            // The runtime refuses a worker of another build, so this means
            // the manifest and this file were not built together.
            default => throw new \LogicException("route {$request->route} is not in build " . self::BUILD),
        };
    }

    /** @param list<int|string> $params */
    private static function int(array $params, int $at): int
    {
        $value = $params[$at] ?? null;

        return \is_int($value) ? $value : throw new \LogicException("parameter {$at} is not an int");
    }

    /** @param list<int|string> $params */
    private static function string(array $params, int $at): string
    {
        $value = $params[$at] ?? null;

        return \is_string($value) ? $value : throw new \LogicException("parameter {$at} is not a string");
    }
}
