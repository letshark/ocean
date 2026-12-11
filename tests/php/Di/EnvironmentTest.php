<?php

declare(strict_types=1);

namespace Ocean\Tests\Di;

use Ocean\Di\EnvError;
use Ocean\Di\EnvFailure;
use Ocean\Di\Environment;
use PHPUnit\Framework\Attributes\CoversClass;
use PHPUnit\Framework\TestCase;

#[CoversClass(Environment::class)]
#[CoversClass(EnvFailure::class)]
final class EnvironmentTest extends TestCase
{
    public function testReadsStrings(): void
    {
        $env = Environment::of(['DSN' => 'pgsql://db/app', 'EMPTY' => '']);

        self::assertSame('pgsql://db/app', $env->string('DSN'));
        self::assertSame('', $env->string('EMPTY'), 'set but empty is a value');
        self::assertEquals(new EnvFailure('MISSING', EnvError::NotSet), $env->string('MISSING'));
    }

    public function testReadsIntegersInTheirCanonicalForm(): void
    {
        $env = Environment::of([
            'POOL' => '8',
            'NEGATIVE' => '-3',
            'ZERO' => '0',
            'MAX' => '9223372036854775807',
            'PADDED' => '08',
            'PLUS' => '+8',
            'SPACE' => ' 8',
            'TEXT' => 'eight',
            'FLOAT' => '8.0',
            'OVER' => '9223372036854775808',
            'EMPTY' => '',
        ]);

        self::assertSame(8, $env->int('POOL'));
        self::assertSame(-3, $env->int('NEGATIVE'));
        self::assertSame(0, $env->int('ZERO'));
        self::assertSame(\PHP_INT_MAX, $env->int('MAX'));
        foreach (['PADDED', 'PLUS', 'SPACE', 'TEXT', 'FLOAT', 'OVER', 'EMPTY'] as $name) {
            self::assertEquals(new EnvFailure($name, EnvError::NotAnInt), $env->int($name), $name);
        }
        self::assertEquals(new EnvFailure('MISSING', EnvError::NotSet), $env->int('MISSING'));
    }

    public function testFailuresNameTheVariable(): void
    {
        self::assertSame('the environment variable DSN is not set', (new EnvFailure('DSN', EnvError::NotSet))->message());
        self::assertSame(
            'the environment variable POOL is not an integer written plainly (digits, an optional leading -, no leading zero, within 64 bits)',
            (new EnvFailure('POOL', EnvError::NotAnInt))->message(),
        );
    }

    public function testCollectsEveryFailure(): void
    {
        $env = Environment::of(['A' => 'x', 'N' => 'many']);

        self::assertEquals(
            [new EnvFailure('N', EnvError::NotAnInt), new EnvFailure('M', EnvError::NotSet)],
            Environment::failures($env->string('A'), $env->int('N'), $env->string('M')),
        );
    }

    public function testCollectingWithoutAFailureIsALogicError(): void
    {
        $env = Environment::of(['A' => 'x']);

        $this->expectException(\LogicException::class);
        $this->expectExceptionMessage('Environment::failures() was called without a failure');
        Environment::failures($env->string('A'), 5);
    }

    public function testReadsTheProcessEnvironment(): void
    {
        putenv('OCEAN_ENVIRONMENT_TEST=from the process');

        try {
            self::assertSame('from the process', Environment::fromProcess()->string('OCEAN_ENVIRONMENT_TEST'));
        } finally {
            putenv('OCEAN_ENVIRONMENT_TEST');
        }
    }
}
