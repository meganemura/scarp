# frozen_string_literal: true

# The document of `scarp check --format=json` (docs/json-output.md) as Ruby values. Each class
# mirrors one table of that document, field by field, and reads only its own part of the
# parsed JSON. It does not run scarp.
module Scarp
  # A line counted from 1 and a column counted from 0 in characters.
  Position = Data.define(:line, :column)

  class Position
    def self.from_json(json)
      new(line: json.fetch("line"), column: json.fetch("column"))
    end

    # nil stands for a position the document gives as null.
    def self.optional(json)
      json && from_json(json)
    end
  end

  # One argument of a call. `entries` is set on a braced hash: its symbol keys to the types of
  # their values.
  Argument = Data.define(:node, :type, :entries)

  class Argument
    def self.from_json(json)
      new(node: json.fetch("node"), type: json.fetch("type"), entries: json["entries"])
    end

    def self.list(json)
      json&.map { from_json(_1) }
    end
  end

  # `&value` passed to a call: its type, nil for a bare `&` or an unknown type.
  BlockPass = Data.define(:type)

  class BlockPass
    def self.from_json(json)
      json.key?("block_pass") ? new(type: json["block_pass"]) : nil
    end
  end

  # The context at a diagnostic's start.
  Context = Data.define(:self_type, :class_name, :method_name)

  class Context
    def self.from_json(json)
      json && new(self_type: json.fetch("self_type"), class_name: json.fetch("class_name"),
        method_name: json.fetch("method_name"))
    end
  end

  # The call a diagnostic sits on (its `call` field).
  DiagnosticCall = Data.define(:method_name, :receiver_type, :return_type, :start, :end,
    :arguments, :keywords, :keyword_splats, :block_pass, :self_type)

  class DiagnosticCall
    def self.from_json(json)
      json && new(
        method_name: json.fetch("method_name"),
        receiver_type: json.fetch("receiver_type"),
        return_type: json.fetch("return_type"),
        start: Position.from_json(json.fetch("start")),
        end: Position.from_json(json.fetch("end")),
        arguments: Argument.list(json.fetch("arguments")),
        keywords: json.fetch("keywords"),
        keyword_splats: json.fetch("keyword_splats"),
        block_pass: BlockPass.from_json(json),
        self_type: json["self_type"]
      )
    end
  end

  # The call whose arguments hold a diagnostic's node (its `enclosing_call` field).
  EnclosingCall = Data.define(:method_name, :start, :end, :arguments, :keywords, :keyword_splats,
    :block_pass)

  class EnclosingCall
    def self.from_json(json)
      json && new(
        method_name: json.fetch("method_name"),
        start: Position.from_json(json.fetch("start")),
        end: Position.from_json(json.fetch("end")),
        arguments: Argument.list(json.fetch("arguments")),
        keywords: json.fetch("keywords"),
        keyword_splats: json.fetch("keyword_splats"),
        block_pass: BlockPass.from_json(json)
      )
    end
  end

  Diagnostic = Data.define(:code, :severity, :start, :end, :header, :message, :call, :context,
    :enclosing_call)

  class Diagnostic
    def self.from_json(json)
      new(
        code: json.fetch("code"),
        severity: json.fetch("severity"),
        start: Position.from_json(json.fetch("start")),
        end: Position.from_json(json.fetch("end")),
        header: json.fetch("header"),
        message: json.fetch("message"),
        call: DiagnosticCall.from_json(json["call"]),
        context: Context.from_json(json["context"]),
        enclosing_call: EnclosingCall.from_json(json["enclosing_call"])
      )
    end
  end

  # Code the type checker did not check. `start` and `end` are nil where the whole file is
  # meant.
  Unchecked = Data.define(:reason, :start, :end, :message)

  class Unchecked
    def self.from_json(json)
      new(reason: json.fetch("reason"), start: Position.optional(json["start"]),
        end: Position.optional(json["end"]), message: json["message"])
    end
  end

  # The counts `steep stats` prints for a file.
  Stats = Data.define(:typed_calls, :untyped_calls, :error_calls)

  class Stats
    def self.from_json(json)
      json && new(typed_calls: json.fetch("typed_calls"), untyped_calls: json.fetch("untyped_calls"),
        error_calls: json.fetch("error_calls"))
    end
  end

  # Where a method being defined has its signature: `files` is nil when no signature
  # defines it.
  MethodSignature = Data.define(:files, :method_type)

  class MethodSignature
    def self.from_json(json)
      json && new(files: json.fetch("files"), method_type: json.fetch("method_type"))
    end
  end

  # The context at the root of a receiver chain.
  RootContext = Data.define(:self_type, :class_name, :method_name, :method_signature)

  class RootContext
    def self.from_json(json)
      json && new(self_type: json.fetch("self_type"), class_name: json.fetch("class_name"),
        method_name: json.fetch("method_name"),
        method_signature: MethodSignature.from_json(json.fetch("method_signature")))
    end
  end

  # One link of a receiver chain. `root` is true on the link that carries the context, which
  # the document marks by the presence of `context`; that context can still be nil.
  ChainLink = Data.define(:node, :start, :end, :type, :root, :context, :in_type_env)

  class ChainLink
    def self.from_json(json)
      new(
        node: json.fetch("node"),
        start: Position.from_json(json.fetch("start")),
        end: Position.from_json(json.fetch("end")),
        type: json.fetch("type"),
        root: json.key?("context"),
        context: RootContext.from_json(json["context"]),
        in_type_env: json["in_type_env"]
      )
    end
  end

  # The receiver of a send of the tree.
  Receiver = Data.define(:node, :type)

  class Receiver
    def self.from_json(json)
      json && new(node: json.fetch("node"), type: json.fetch("type"))
    end
  end

  # One call of `--calls`. The fields a call that is no send of the tree lacks are nil
  # (`receiver`, `arguments`, `keywords`, `keyword_splats`).
  Call = Data.define(:method_name, :node, :start, :end, :kind, :receiver_type, :return_type,
    :receiver, :built, :receiver_chain, :arguments, :keywords, :keyword_splats, :block_pass,
    :method_decls, :self_type)

  class Call
    def self.from_json(json)
      new(
        method_name: json.fetch("method_name"),
        node: json.fetch("node"),
        start: Position.from_json(json.fetch("start")),
        end: Position.from_json(json.fetch("end")),
        kind: json.fetch("kind"),
        receiver_type: json.fetch("receiver_type"),
        return_type: json.fetch("return_type"),
        receiver: Receiver.from_json(json["receiver"]),
        built: json.fetch("built", false),
        receiver_chain: json["receiver_chain"]&.map { ChainLink.from_json(_1) },
        arguments: Argument.list(json["arguments"]),
        keywords: json["keywords"],
        keyword_splats: json["keyword_splats"],
        block_pass: BlockPass.from_json(json),
        method_decls: json["method_decls"],
        self_type: json["self_type"]
      )
    end

    def untyped?
      kind == "untyped"
    end
  end

  # A Ruby or signature file. The fields of Ruby files are nil on a signature file, and
  # `calls` is nil unless the check asked for calls.
  FileResult = Data.define(:path, :kind, :status, :unchecked, :stats, :diagnostics, :calls)

  class FileResult
    def self.from_json(json)
      new(
        path: json.fetch("path"),
        kind: json.fetch("kind"),
        status: json["status"],
        unchecked: json["unchecked"]&.map { Unchecked.from_json(_1) },
        stats: Stats.from_json(json["stats"]),
        diagnostics: json.fetch("diagnostics").map { Diagnostic.from_json(_1) },
        calls: json["calls"]&.map { Call.from_json(_1) }
      )
    end

    def ruby?
      kind == "ruby"
    end

    def signature?
      kind == "signature"
    end
  end

  # A directory a target's environment loader reads. `path` is nil when the library cannot be
  # found.
  Library = Data.define(:name, :version, :path)

  class Library
    def self.from_json(json)
      new(name: json.fetch("name"), version: json.fetch("version"), path: json.fetch("path"))
    end
  end

  # The state of a target's rbs collection.
  Collection = Data.define(:config, :lockfile, :status, :message, :directory)

  class Collection
    def self.from_json(json)
      json && new(config: json.fetch("config"), lockfile: json.fetch("lockfile"),
        status: json.fetch("status"), message: json.fetch("message"), directory: json["directory"])
    end
  end

  Target = Data.define(:name, :source_files, :signature_files, :libraries, :library_error,
    :collection)

  class Target
    def self.from_json(json)
      new(
        name: json.fetch("name"),
        source_files: json.fetch("source_files"),
        signature_files: json.fetch("signature_files"),
        libraries: json.fetch("libraries").map { Library.from_json(_1) },
        library_error: json.fetch("library_error"),
        collection: Collection.from_json(json.fetch("collection"))
      )
    end
  end

  # The document version this layer reads. A new field keeps the version; a removed or renamed
  # one raises it, so a document of another version is refused, not misread.
  DOCUMENT_VERSION = 1

  # The whole document, with the exit status of the check: 0 when no diagnostic is kept, 1
  # when one is.
  Result = Data.define(:version, :files, :targets, :status)

  class Result
    def self.from_json(json, status: nil)
      version = json.fetch("version")
      unless version == DOCUMENT_VERSION
        raise Error, "scarp wrote a document of version #{version}; this gem reads version #{DOCUMENT_VERSION}"
      end

      new(
        version: version,
        files: json.fetch("files").map { FileResult.from_json(_1) },
        targets: json.fetch("targets").map { Target.from_json(_1) },
        status: status
      )
    end

    def diagnostics
      files.flat_map(&:diagnostics)
    end

    def success?
      status == 0
    end
  end
end
