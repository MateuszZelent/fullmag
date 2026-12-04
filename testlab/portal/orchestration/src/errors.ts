import type { ValidationIssue } from "@testlab/contracts";

export class TestLabError extends Error {
  readonly statusCode: number;
  readonly code: string;
  readonly issues: readonly ValidationIssue[];

  constructor(
    statusCode: number,
    code: string,
    message: string,
    issues: readonly ValidationIssue[] = [],
  ) {
    super(message);
    this.name = "TestLabError";
    this.statusCode = statusCode;
    this.code = code;
    this.issues = issues;
  }
}

export class ValidationError extends TestLabError {
  constructor(message: string, issues: readonly ValidationIssue[] = []) {
    super(400, "VALIDATION_ERROR", message, issues);
    this.name = "ValidationError";
  }
}

export class ForbiddenError extends TestLabError {
  constructor(message: string, code = "FORBIDDEN") {
    super(403, code, message);
    this.name = "ForbiddenError";
  }
}

export class NotFoundError extends TestLabError {
  constructor(message: string, code = "NOT_FOUND") {
    super(404, code, message);
    this.name = "NotFoundError";
  }
}

export class ConflictError extends TestLabError {
  constructor(message: string, code = "CONFLICT") {
    super(409, code, message);
    this.name = "ConflictError";
  }
}

export class LeaseMismatchError extends TestLabError {
  constructor(message: string) {
    super(409, "LEASE_MISMATCH", message);
    this.name = "LeaseMismatchError";
  }
}
