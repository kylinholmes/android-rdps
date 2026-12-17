package com.androidrdps.helper;

public final class JsonWriter {
    private final StringBuilder sb = new StringBuilder(1024);

    public JsonWriter beginObject() {
        sb.append('{');
        return this;
    }

    public JsonWriter endObject() {
        trimTrailingComma();
        sb.append('}');
        return this;
    }

    public JsonWriter beginArray() {
        sb.append('[');
        return this;
    }

    public JsonWriter endArray() {
        trimTrailingComma();
        sb.append(']');
        return this;
    }

    public JsonWriter key(String name) {
        appendQuoted(name);
        sb.append(':');
        return this;
    }

    public JsonWriter value(String v) {
        if (v == null) {
            sb.append("null");
        } else {
            appendQuoted(v);
        }
        sb.append(',');
        return this;
    }

    public JsonWriter value(long v) {
        sb.append(v).append(',');
        return this;
    }

    public JsonWriter value(boolean v) {
        sb.append(v ? "true" : "false").append(',');
        return this;
    }

    public JsonWriter nullValue() {
        sb.append("null,");
        return this;
    }

    public JsonWriter commaAfterComposite() {
        sb.append(',');
        return this;
    }

    private void trimTrailingComma() {
        int len = sb.length();
        if (len > 0 && sb.charAt(len - 1) == ',') {
            sb.setLength(len - 1);
        }
    }

    private void appendQuoted(String s) {
        sb.append('"');
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"':
                    sb.append("\\\"");
                    break;
                case '\\':
                    sb.append("\\\\");
                    break;
                case '\b':
                    sb.append("\\b");
                    break;
                case '\f':
                    sb.append("\\f");
                    break;
                case '\n':
                    sb.append("\\n");
                    break;
                case '\r':
                    sb.append("\\r");
                    break;
                case '\t':
                    sb.append("\\t");
                    break;
                default:
                    if (c < 0x20) {
                        sb.append(String.format("\\u%04x", (int) c));
                    } else {
                        sb.append(c);
                    }
                    break;
            }
        }
        sb.append('"');
    }

    @Override
    public String toString() {
        trimTrailingComma();
        return sb.toString();
    }
}
