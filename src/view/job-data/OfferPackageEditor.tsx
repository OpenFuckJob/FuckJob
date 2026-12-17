import { Input, InputNumber, Tag } from "antd";
import type { OfferPackage } from "../../types/job-detail";

export interface OfferPackageEditorProps {
  offer: OfferPackage;
  estimatedAnnualWan: string | null;
  onUpdateOffer: (patch: Partial<OfferPackage>) => void;
}

export function OfferPackageEditor({
  offer,
  estimatedAnnualWan,
  onUpdateOffer,
}: OfferPackageEditorProps) {
  return (
    <div className="brief-offer">
      <div className="brief-subblock-head">
        <span className="brief-subblock-title">Offer 对比</span>
        {estimatedAnnualWan && (
          <Tag color="gold" style={{ margin: 0, fontWeight: 600 }}>
            预估年包 {estimatedAnnualWan} 万
          </Tag>
        )}
      </div>
      <div className="brief-offer-grid">
        <div className="brief-offer-field">
          <span className="brief-meta-label">月薪</span>
          <InputNumber
            size="small"
            aria-label="月薪"
            min={0}
            step={1}
            placeholder="如 30"
            suffix="K"
            style={{ width: "100%" }}
            value={offer.base_monthly_k ?? null}
            onChange={(val) =>
              onUpdateOffer({
                base_monthly_k: typeof val === "number" ? val : null,
              })
            }
          />
        </div>
        <div className="brief-offer-field">
          <span className="brief-meta-label">薪资月数</span>
          <InputNumber
            size="small"
            aria-label="薪资月数"
            min={1}
            max={36}
            step={0.5}
            placeholder="如 16"
            suffix="个月"
            style={{ width: "100%" }}
            value={offer.months ?? null}
            onChange={(val) =>
              onUpdateOffer({
                months: typeof val === "number" ? val : null,
              })
            }
          />
        </div>
        <div className="brief-offer-field">
          <span className="brief-meta-label">年终奖</span>
          <Input
            size="small"
            aria-label="年终奖"
            placeholder="考核与发放说明"
            value={offer.bonus_note ?? ""}
            onChange={(event) => onUpdateOffer({ bonus_note: event.target.value })}
          />
        </div>
        <div className="brief-offer-field">
          <span className="brief-meta-label">期权股票</span>
          <Input
            size="small"
            aria-label="期权股票"
            placeholder="归属周期与数量"
            value={offer.equity_note ?? ""}
            onChange={(event) => onUpdateOffer({ equity_note: event.target.value })}
          />
        </div>
        <div className="brief-offer-field">
          <span className="brief-meta-label">签字费</span>
          <Input
            size="small"
            aria-label="签字费"
            placeholder="签字费或补贴"
            value={offer.sign_on_note ?? ""}
            onChange={(event) => onUpdateOffer({ sign_on_note: event.target.value })}
          />
        </div>
        <div className="brief-offer-field">
          <span className="brief-meta-label">通勤情况</span>
          <Input
            size="small"
            aria-label="通勤情况"
            placeholder="通勤时长与办公方式"
            value={offer.commute_note ?? ""}
            onChange={(event) => onUpdateOffer({ commute_note: event.target.value })}
          />
        </div>
        <div className="brief-offer-field">
          <span className="brief-meta-label">截止日期</span>
          <Input
            size="small"
            aria-label="截止日期"
            placeholder="YYYY-MM-DD"
            value={offer.deadline ?? ""}
            onChange={(event) => onUpdateOffer({ deadline: event.target.value })}
          />
        </div>
      </div>
    </div>
  );
}

export default OfferPackageEditor;
