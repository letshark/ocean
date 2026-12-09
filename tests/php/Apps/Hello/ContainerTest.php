<?php

declare(strict_types=1);

namespace Ocean\Tests\Apps\Hello;

use Ocean\Artifact\Container;
use Ocean\Di\EnvError;
use Ocean\Di\EnvFailure;
use Ocean\Di\Environment;
use Ocean\Http\Request;
use Ocean\Worker\Frame\RequestFrame;
use PHPUnit\Framework\Attributes\CoversNothing;
use PHPUnit\Framework\TestCase;

require_once \dirname(__DIR__, 3) . '/apps/hello/artifact/Container.php';

/**
 * The hello app's compiled container, in the shape `sea build` will
 * generate: environment read at boot, worker-scoped services built once,
 * request-scoped ones per request.
 */
#[CoversNothing]
final class ContainerTest extends TestCase
{
    private const array ENV = ['HELLO_GREETING' => 'Hello', 'HELLO_MAX_QUANTITY' => '100'];

    public function testBootsFromTheEnvironment(): void
    {
        $container = Container::boot(Environment::of(self::ENV));

        self::assertInstanceOf(Container::class, $container);
        self::assertSame('Hello from an Action', $container->hello(self::request('/hello'))()->body);
    }

    public function testAMissingOrMalformedVariableStopsTheBoot(): void
    {
        self::assertEquals(
            new EnvFailure('HELLO_GREETING', EnvError::NotSet),
            Container::boot(Environment::of(['HELLO_MAX_QUANTITY' => '100'])),
        );
        self::assertEquals(
            new EnvFailure('HELLO_MAX_QUANTITY', EnvError::NotAnInt),
            Container::boot(Environment::of(['HELLO_GREETING' => 'Hi', 'HELLO_MAX_QUANTITY' => 'many'])),
        );
    }

    public function testWorkerScopedServicesAreSharedAndRequestScopedOnesAreNot(): void
    {
        $container = Container::boot(Environment::of(self::ENV));
        self::assertInstanceOf(Container::class, $container);

        // The same instance for every request of this worker.
        self::assertSame($container->showOrderAction, $container->showOrderAction);

        // A new one per request, holding that request.
        $first = $container->hello(self::request('/hello?name=Ocean'));
        $second = $container->hello(self::request('/hello?name=Laut'));
        self::assertNotSame($first, $second);
        self::assertSame('Hello from Ocean', $first()->body);
        self::assertSame('Hello from Laut', $second()->body);
    }

    public function testTheConfiguredLimitReachesTheDomain(): void
    {
        $container = Container::boot(Environment::of(['HELLO_GREETING' => 'Hello', 'HELLO_MAX_QUANTITY' => '5']));
        self::assertInstanceOf(Container::class, $container);
        $place = static fn (string $body): int => ($container->placeOrderAction)(
            Request::fromFrame(new RequestFrame(1, 4, [], 'POST', '/orders', [], $body)),
        )->status;

        self::assertSame(201, $place('{"quantity":5}'));
        self::assertSame(422, $place('{"quantity":6}'));
    }

    private static function request(string $target): Request
    {
        return Request::fromFrame(new RequestFrame(1, 0, [], 'GET', $target, [], ''));
    }
}
