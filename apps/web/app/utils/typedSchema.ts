import type { TypedSchema, TypedSchemaError } from 'vee-validate';
import type { ZodType } from 'zod';

/**
 * Adapt a Zod schema to the VeeValidate v4 `TypedSchema` contract.
 * `@vee-validate/zod` still peers on Zod 3 while the project pins
 * Zod 4, so this small adapter keeps the chosen stack (VeeValidate +
 * Zod) without a downgrade.
 *
 * The return value must be an object carrying the `VVTypedSchema`
 * marker and an async `parse` method: VeeValidate only treats a
 * validation schema as a typed schema when both are present
 * (`isTypedSchema`). Returning a plain function instead makes
 * VeeValidate fall back to per-field object-schema validation, which
 * silently passes every submit without running the Zod rules.
 *
 * `parse` resolves with the parsed (possibly coerced/transformed)
 * values on success, or with one entry per failing field path on
 * failure, which is what blocks `handleSubmit` and populates the
 * per-field error bag. Server field errors are mapped separately
 * through the form `setFieldError` API when needed.
 *
 * The schema is exposed as `TypedSchema<TOutput, TOutput>` rather
 * than with the raw Zod input type: coerced fields (`z.coerce.*`)
 * have `unknown` input, which would degrade every `defineField`
 * model bound to them to `unknown`. Runtime parsing still receives
 * the raw form values and coerces them through Zod as usual.
 */
export function toTypedSchema<TOutput>(
  schema: ZodType<TOutput, unknown>,
): TypedSchema<TOutput, TOutput> {
  return {
    __type: 'VVTypedSchema',
    async parse(values) {
      const result = schema.safeParse(values);
      if (result.success) {
        return { value: result.data, errors: [] };
      }
      const errorsByPath = new Map<string, string[]>();
      for (const issue of result.error.issues) {
        const path = formatIssuePath(issue.path);
        const messages = errorsByPath.get(path);
        if (messages) {
          messages.push(issue.message);
        } else {
          errorsByPath.set(path, [issue.message]);
        }
      }
      const errors: TypedSchemaError[] = [...errorsByPath].map(
        ([path, messages]) => ({ path, errors: messages }),
      );
      return { errors };
    },
    describe(path) {
      const field = path ? lookupFieldSchema(schema, String(path)) : undefined;
      if (!field) {
        return { required: false, exists: path === undefined };
      }
      return { required: !field.safeParse(undefined).success, exists: true };
    },
  };
}

/**
 * Render a Zod issue path in the VeeValidate path syntax, using
 * bracket notation for array indices (for example `items[0].name`).
 * Form-level issues without a path map to the empty path.
 */
function formatIssuePath(path: readonly PropertyKey[]): string {
  let formatted = '';
  for (const segment of path) {
    if (typeof segment === 'number') {
      formatted += `[${segment}]`;
    } else {
      formatted += formatted ? `.${String(segment)}` : String(segment);
    }
  }
  return formatted;
}

/**
 * Resolve the field schema for a top-level form path when the root
 * schema is a Zod object; returns `undefined` for any other shape so
 * `describe` can report the field as unknown instead of guessing.
 */
function lookupFieldSchema(
  schema: ZodType<unknown, unknown>,
  path: string,
): ZodType<unknown, unknown> | undefined {
  const shape = (schema as { shape?: Record<string, unknown> }).shape;
  const field = shape?.[path];
  return field && typeof (field as ZodType).safeParse === 'function'
    ? (field as ZodType<unknown, unknown>)
    : undefined;
}
