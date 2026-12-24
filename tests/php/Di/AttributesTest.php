<?php

declare(strict_types=1);

namespace Ocean\Tests\Di;

use Ocean\Di\Binds;
use Ocean\Di\Env;
use Ocean\Di\RequestScoped;
use Ocean\TestApps\Hello\Greeter;
use Ocean\TestApps\Hello\Orders\Domain\OrderRepository;
use Ocean\TestApps\Hello\Orders\Infra\InMemoryOrderRepository;
use Ocean\TestApps\Hello\Orders\PlaceOrder\PlaceOrderHandler;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

/**
 * The DI attributes as `sea build` will read them (here through
 * reflection, which only the tests use), on the hello app.
 */
#[CoversClass(Binds::class)]
#[CoversClass(Env::class)]
#[CoversClass(RequestScoped::class)]
final class AttributesTest extends TestCase
{
    public function testWhereEachAttributeMayGo(): void
    {
        self::assertSame(\Attribute::TARGET_CLASS | \Attribute::IS_REPEATABLE, self::flags(Binds::class));
        self::assertSame(\Attribute::TARGET_CLASS, self::flags(RequestScoped::class));
        self::assertSame(\Attribute::TARGET_PARAMETER, self::flags(Env::class));
    }

    public function testTheHelloAppDeclaresItsServices(): void
    {
        $binds = (new \ReflectionClass(InMemoryOrderRepository::class))->getAttributes(Binds::class);
        self::assertSame(OrderRepository::class, $binds[0]->newInstance()->interface);

        self::assertCount(1, (new \ReflectionClass(Greeter::class))->getAttributes(RequestScoped::class));
        self::assertSame(['greeting' => 'HELLO_GREETING'], self::envParameters(Greeter::class));
        self::assertSame(['maxQuantity' => 'HELLO_MAX_QUANTITY'], self::envParameters(PlaceOrderHandler::class));
    }

    /** @param class-string $attribute */
    private static function flags(string $attribute): int
    {
        return (new \ReflectionClass($attribute))->getAttributes(\Attribute::class)[0]->newInstance()->flags;
    }

    /**
     * @param class-string $class
     *
     * @return array<string, string>
     */
    private static function envParameters(string $class): array
    {
        $names = [];
        foreach ((new \ReflectionClass($class))->getConstructor()?->getParameters() ?? [] as $parameter) {
            foreach ($parameter->getAttributes(Env::class) as $env) {
                $names[$parameter->getName()] = $env->newInstance()->name;
            }
        }

        return $names;
    }
}
