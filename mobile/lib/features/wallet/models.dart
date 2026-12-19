import '../../core/json_helpers.dart';
import '../../core/money.dart';

class Wallet {
  const Wallet({
    required this.id,
    required this.ownerId,
    required this.currency,
    required this.createdAt,
  });

  final String id;
  final String ownerId;
  final String currency;
  final DateTime createdAt;

  factory Wallet.fromJson(Map<String, dynamic> json) => Wallet(
        id: requireString(json, 'id'),
        ownerId: requireString(json, 'owner_id'),
        currency: requireString(json, 'currency'),
        createdAt: requireTimestamp(json, 'created_at'),
      );

  Map<String, dynamic> toJson() => {
        'id': id,
        'owner_id': ownerId,
        'currency': currency,
        'created_at': createdAt.toUtc().toIso8601String(),
      };
}

class WalletBalance {
  const WalletBalance({required this.walletId, required this.balance});

  final String walletId;
  final Money balance;

  factory WalletBalance.fromJson(Map<String, dynamic> json) => WalletBalance(
        walletId: requireString(json, 'wallet_id'),
        balance: Money.fromJson(json['balance']),
      );
}

class WalletEntry {
  const WalletEntry({
    required this.id,
    required this.transactionId,
    required this.direction,
    required this.amount,
    required this.createdAt,
  });

  final int id;
  final String transactionId;
  final String direction;
  final Money amount;
  final DateTime createdAt;

  bool get isCredit => direction == 'credit';

  factory WalletEntry.fromJson(Map<String, dynamic> json) => WalletEntry(
        id: requireInt(json, 'id'),
        transactionId: requireString(json, 'transaction_id'),
        direction: requireString(json, 'direction'),
        amount: Money.fromJson(json['amount']),
        createdAt: requireTimestamp(json, 'created_at'),
      );
}

class EntryPage {
  const EntryPage({required this.entries, required this.nextCursor});

  final List<WalletEntry> entries;
  final String nextCursor;

  bool get hasMore => nextCursor.isNotEmpty;
}

class DepositReceipt {
  const DepositReceipt({
    required this.transactionId,
    required this.walletId,
    required this.amount,
    required this.createdAt,
  });

  final String transactionId;
  final String walletId;
  final Money amount;
  final DateTime createdAt;

  factory DepositReceipt.fromJson(Map<String, dynamic> json) => DepositReceipt(
        transactionId: requireString(json, 'transaction_id'),
        walletId: requireString(json, 'wallet_id'),
        amount: Money.fromJson(json['amount']),
        createdAt: requireTimestamp(json, 'created_at'),
      );
}
