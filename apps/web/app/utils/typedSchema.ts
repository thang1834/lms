import type { ZodType } from 'zod';

/**
 * Adapt a Zod schema to the VeeValidate validation-schema function
 * shape. `@vee-validate/zod` still peers on Zod 3 while the project
 * pins Zod 4, so this small adapter keeps the chosen stack
 * (VeeValidate + Zod) without a downgrade. Server field errors are
 * mapped separately through the form `setFieldError` API when needed.
 */
export function toTypedSchema<T>(schema: ZodType<T>) {
  return (values: Record<string, unknown>) => {
    const result = schema.safeParse(values);
    if (result.success) return { values: result.data, errors: {} };
    const errors: Record<string, string> = {};
    for (const issue of result.error.issues) {
      const field = String(issue.path[0] ?? '');
      if (field && !errors[field]) errors[field] = issue.message;
    }
    return { values: {}, errors };
  };
}
