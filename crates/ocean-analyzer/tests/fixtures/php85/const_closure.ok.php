<?php

declare(strict_types=1);

namespace Fixture\ConstClosure;

#[\Attribute(\Attribute::TARGET_PROPERTY)]
final readonly class Rule
{
    /**
     * @param \Closure(mixed): bool $check
     */
    public function __construct(
        public \Closure $check,
    ) {}
}

final readonly class Signup
{
    public function __construct(
        #[Rule(static function (mixed $value): bool {
            return \is_string($value) && $value !== '';
        })]
        public string $name,
    ) {}
}

/**
 * @param \Closure(int): bool $rule
 */
function check(int $number, \Closure $rule = static function (int $number): bool {
    return $number > 0;
}): bool {
    return $rule($number);
}

/** @var \Closure(string): int */
const LENGTH = strlen(...);

const UNDOCUMENTED = strlen(...); // false-positive: non-documented-constant (the type of a closure in a constant is not inferred; @var above works around it)

$rule = new \ReflectionProperty(Signup::class, 'name')->getAttributes(Rule::class)[0]->newInstance();
echo var_export(check(3), true), ' ', var_export(($rule->check)('x'), true), ' ', (LENGTH)('abc'), "\n";
